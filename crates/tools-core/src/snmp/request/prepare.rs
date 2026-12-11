use std::{net::SocketAddr, time::Duration};

use itertools::Either::{Left, Right};

use super::{
    plan::{
        GetItemsPlan, PlannedOid, PlannedOperation, PlannedPhase, PlannedPhases, ScenarioPlan,
        SetBinding, discovery_profile,
    },
    response::{ScenarioOutcome, SnmpGetSample},
    specifications::{ScenarioSpec, ValueDecoder},
    target::SnmpWriteAccess,
};
use crate::{
    Scn,
    snmp::{
        Community, DeviceProfile, OidValueDisplayFn, PhaseCycleError, PreparedPhaseControl,
        PreparedPhaseCycle, ScenarioError, SnmpClient, SnmpClientConfig, SnmpError, SnmpInputError,
        SnmpOid, SnmpValue, Target, phase_control::prepare_phase_procedure,
    },
    stage::Stage,
};

/// Transport settings for preparing and executing an SNMP request.
#[derive(Debug, Clone, Copy)]
pub struct SnmpRequestOptions {
    /// Timeout for each SNMP exchange, including SCN discovery when required.
    pub timeout: Duration,
}

impl Default for SnmpRequestOptions {
    fn default() -> Self {
        Self {
            timeout: async_snmp::DEFAULT_TIMEOUT,
        }
    }
}

/// Plans, prepares, and executes one pass of a declarative SNMP scenario.
///
/// # Errors
///
/// Returns an error if planning, preparation, or execution fails.
pub async fn run(
    specification: ScenarioSpec,
    options: SnmpRequestOptions,
) -> Result<ScenarioOutcome, ScenarioError> {
    specification
        .plan()?
        .prepare(options)
        .await?
        .execute()
        .await
}

impl ScenarioPlan {
    /// Opens the required transport and resolves any OIDs waiting for SCN discovery.
    ///
    /// Preparation can issue reads for discovery. SET and phase commands run in
    /// [PreparedScenario::execute].
    ///
    /// # Errors
    ///
    /// Returns an error if an SCN is required and unavailable, the transport or
    /// discovery fails, or the discovered SCN produces invalid addressing or values.
    pub async fn prepare(
        self,
        options: SnmpRequestOptions,
    ) -> Result<PreparedScenario, ScenarioError> {
        let profile = self.profile();
        let target = self.target;
        let (operation, discovered_scn) = match self.operation {
            PlannedOperation::Get { community, items } => {
                let discovery = items.discovery_profile()?;
                let (request, scn) =
                    prepare_get_items(target, community, items, discovery, options).await?;
                (PreparedOperation::Get(request), scn)
            }
            PlannedOperation::Set { access, items } => {
                let (request, scn) =
                    prepare_set_items(target, access, items, profile, options).await?;
                (PreparedOperation::Set(request), scn)
            }
            PlannedOperation::Phase(phase) => {
                let PlannedPhase {
                    access,
                    procedure,
                    phases,
                } = *phase;
                let discovery = discovery_profile(profile, procedure.addresses())?;
                let controller =
                    prepare_phase_procedure(target, access, procedure, discovery, options).await;
                let (controller, scn) = match &phases {
                    PlannedPhases::Single { .. } => controller?,
                    PlannedPhases::Cycle(_) => controller.map_err(PhaseCycleError::from)?,
                };
                let operation = match phases {
                    PlannedPhases::Single { stage, value } => PreparedOperation::RequestPhase {
                        controller: Box::new(controller),
                        stage,
                        value,
                    },
                    PlannedPhases::Cycle(steps) => PreparedOperation::PhaseCycle(Box::new(
                        PreparedPhaseCycle::new(controller, steps),
                    )),
                };
                (operation, scn)
            }
        };
        Ok(PreparedScenario {
            operation,
            scn: self.scn.or(discovered_scn),
        })
    }
}

/// A scenario with transport, instance OIDs, and any write values prepared.
#[derive(Debug)]
pub struct PreparedScenario {
    operation: PreparedOperation,
    scn: Option<Scn>,
}

#[derive(Debug)]
#[expect(
    clippy::large_enum_variant,
    reason = "Keep prepared GET and SET requests inline"
)]
enum PreparedOperation {
    Get(PreparedGet),
    Set(PreparedSet),
    RequestPhase {
        controller: Box<PreparedPhaseControl>,
        stage: Stage,
        value: SnmpValue,
    },
    PhaseCycle(Box<PreparedPhaseCycle>),
}

impl PreparedScenario {
    /// Returns the resolved UDP address used by the prepared operation.
    pub fn peer_addr(&self) -> SocketAddr {
        match &self.operation {
            PreparedOperation::Get(request) => request.client.socket_addr(),
            PreparedOperation::Set(request) => request.client.socket_addr(),
            PreparedOperation::RequestPhase { controller, .. } => controller.peer_addr(),
            PreparedOperation::PhaseCycle(cycle) => cycle.controller().peer_addr(),
        }
    }

    /// Returns the SCN supplied to the plan or discovered during preparation.
    pub const fn scn(&self) -> Option<&Scn> {
        self.scn.as_ref()
    }

    /// Iterates over final instance OIDs in item or phase procedure order.
    ///
    /// Phase cycles list the procedure's OIDs once. Discovery reads are part
    /// of preparation and do not appear in this list.
    pub fn oids(&self) -> impl Iterator<Item = SnmpOid> + '_ {
        match &self.operation {
            PreparedOperation::Get(request) => Left(request.oids.iter().cloned().map(SnmpOid::new)),
            PreparedOperation::Set(request) => Right(Left(
                request
                    .bindings
                    .iter()
                    .map(|(oid, _)| SnmpOid::new(oid.clone())),
            )),
            PreparedOperation::RequestPhase { controller, .. } => {
                Right(Right(controller.oids().cloned()))
            }
            PreparedOperation::PhaseCycle(cycle) => {
                Right(Right(cycle.controller().oids().cloned()))
            }
        }
    }

    /// Borrows the prepared GET when the scenario reads objects.
    pub const fn as_get(&self) -> Option<&PreparedGet> {
        match &self.operation {
            PreparedOperation::Get(request) => Some(request),
            _ => None,
        }
    }

    /// Borrows the prepared SET when the scenario writes object bindings.
    pub const fn as_set(&self) -> Option<&PreparedSet> {
        match &self.operation {
            PreparedOperation::Set(request) => Some(request),
            _ => None,
        }
    }

    /// Executes one pass. Each call issues the operation again from the beginning.
    ///
    /// A phase acknowledgement confirms receipt of the command. A cycle waits
    /// after every acknowledgement, including the final one.
    ///
    /// # Errors
    ///
    /// Returns an error if an exchange fails. A failed or cancelled write scenario
    /// may have already changed the device state.
    pub async fn execute(&mut self) -> Result<ScenarioOutcome, ScenarioError> {
        match &mut self.operation {
            PreparedOperation::Get(request) => Ok(ScenarioOutcome::Get(request.execute().await?)),
            PreparedOperation::Set(request) => {
                request.execute().await?;
                Ok(ScenarioOutcome::SetAcknowledged)
            }
            PreparedOperation::RequestPhase {
                controller,
                stage,
                value,
            } => {
                controller.send_phase(value.clone()).await?;
                Ok(ScenarioOutcome::PhaseAcknowledged {
                    stage: stage.clone(),
                })
            }
            PreparedOperation::PhaseCycle(cycle) => {
                cycle.execute().await?;
                Ok(ScenarioOutcome::PhaseCycleCompleted)
            }
        }
    }
}

async fn prepare_get_items(
    target: Target,
    community: Community,
    plan: GetItemsPlan,
    discovery: Option<&DeviceProfile>,
    options: SnmpRequestOptions,
) -> Result<(PreparedGet, Option<Scn>), SnmpError> {
    tracing::info!("Creating SNMP read client");
    let client = connect(target, community, options).await?;
    let scn = discover_scn(discovery, &client).await?;
    let plan = if let Some(scn) = &scn {
        plan.with_scn(scn)?
    } else {
        plan
    };
    Ok((PreparedGet::new(client, plan), scn))
}

async fn prepare_set_items(
    target: Target,
    access: SnmpWriteAccess,
    mut items: Vec<(PlannedOid, SetBinding)>,
    profile: Option<&'static DeviceProfile>,
    options: SnmpRequestOptions,
) -> Result<(PreparedSet, Option<Scn>), SnmpError> {
    let discovery = discovery_profile(profile, items.iter().map(|(oid, _)| oid))?;
    let clients = prepare_write_clients(target, access, options, discovery.is_some()).await?;
    let scn = discover_scn(discovery, clients.reader()).await?;
    if let Some(scn) = &scn {
        for (oid, _) in &mut items {
            oid.bind_utc_scn(scn)?;
        }
    }
    let items = items
        .into_iter()
        .enumerate()
        .map(|(pos, (oid, binding))| {
            let oid = oid.into_oid();
            let value = binding.finish(pos, &oid, profile)?;
            Ok((oid, value))
        })
        .collect::<Result<Vec<_>, SnmpInputError>>()?;
    Ok((PreparedSet::new(clients.writer, items), scn))
}

pub(in crate::snmp) async fn discover_scn(
    profile: Option<&DeviceProfile>,
    client: &SnmpClient,
) -> Result<Option<Scn>, SnmpError> {
    let Some(profile) = profile else {
        return Ok(None);
    };
    tracing::info!(profile = profile.name(), "Discovering SNMP site identifier");
    profile.discover_scn(client).await.map(Some)
}

pub(crate) struct WriteClients {
    pub(crate) writer: SnmpClient,
    pub(crate) reader: Option<SnmpClient>,
}

impl WriteClients {
    pub(crate) fn reader(&self) -> &SnmpClient {
        self.reader.as_ref().unwrap_or(&self.writer)
    }
}

pub(crate) async fn prepare_write_clients(
    target: impl Into<Target>,
    access: SnmpWriteAccess,
    options: SnmpRequestOptions,
    needs_reader: bool,
) -> Result<WriteClients, SnmpError> {
    tracing::info!("Creating SNMP write client");
    let writer = connect(target, access.write, options).await?;
    let reader = match access.read {
        Some(community) if needs_reader && community != writer.config().community => {
            tracing::info!("Creating a separate SNMP read client");
            Some(connect(writer.socket_addr(), community, options).await?)
        }
        _ => None,
    };
    Ok(WriteClients { writer, reader })
}

async fn connect(
    target: impl Into<Target>,
    community: Community,
    options: SnmpRequestOptions,
) -> Result<SnmpClient, SnmpError> {
    SnmpClient::new(SnmpClientConfig {
        target: target.into(),
        community,
        timeout: options.timeout,
        retries: 0,
        retry_delay: Duration::ZERO,
    })
    .await
}

/// An SNMP GET with its client, instance OIDs, and response parsers prepared.
#[derive(derive_more::Debug)]
pub struct PreparedGet {
    #[debug(skip)]
    client: SnmpClient,
    oids: Vec<async_snmp::Oid>,
    fields: Vec<PreparedGetFields>,
}

#[derive(Debug)]
struct PreparedGetFields {
    name: Option<String>,
    decoder: Option<OidValueDisplayFn>,
}

impl PreparedGet {
    fn new(client: SnmpClient, plan: GetItemsPlan) -> Self {
        let profile = plan.profile();
        let (oids, fields) = plan
            .into_items()
            .into_iter()
            .map(|item| {
                let (oid, label, decoding) = item.into_parts();
                let object = profile.and_then(|profile| profile.find_instance(&oid));
                let decoder = match decoding {
                    ValueDecoder::Raw => None,
                    ValueDecoder::Profile => object.and_then(|object| object.read?.interpret),
                    ValueDecoder::Custom(decoder) => Some(decoder),
                };
                let name = label.or_else(|| object?.mib_name.map(str::to_owned));
                (oid.inner().clone(), PreparedGetFields { name, decoder })
            })
            .unzip();
        Self {
            client,
            oids,
            fields,
        }
    }

    /// Reads the prepared OIDs, returning raw values and any parsed values.
    ///
    /// Each sample retains its raw value and reports a parser failure in
    /// [`SnmpGetSample::decode_error`]. This operation can be called repeatedly.
    ///
    /// # Errors
    ///
    /// Returns an error if the GET exchange fails.
    pub async fn execute(&self) -> Result<Vec<SnmpGetSample>, SnmpError> {
        let varbinds = self.client.get_wire_oids(&self.oids).await?;

        Ok(varbinds
            .into_iter()
            .zip(&self.fields)
            .map(|(varbind, fields)| {
                let (value, decode_error) =
                    match fields.decoder.map(|decode| decode(&varbind.value)) {
                        Some(Ok(value)) => (Some(value), None),
                        Some(Err(error)) => (None, Some(Box::new(error))),
                        None => (None, None),
                    };
                SnmpGetSample {
                    oid_name: fields.name.clone(),
                    oid: varbind.oid,
                    raw_value: varbind.value,
                    value,
                    decode_error,
                }
            })
            .collect())
    }
}

/// An SNMP SET with its client and instance OIDs prepared.
#[derive(derive_more::Debug)]
pub struct PreparedSet {
    #[debug(skip)]
    client: SnmpClient,
    bindings: Vec<(async_snmp::Oid, async_snmp::Value)>,
}

impl PreparedSet {
    pub(super) fn new(client: SnmpClient, items: Vec<(SnmpOid, async_snmp::Value)>) -> Self {
        let bindings = items
            .into_iter()
            .map(|(oid, value)| (oid.inner().clone(), value))
            .collect();
        Self { client, bindings }
    }

    /// Returns the final instance OIDs and encoded values in request order.
    pub fn bindings(&self) -> impl ExactSizeIterator<Item = (SnmpOid, SnmpValue)> + '_ {
        self.bindings
            .iter()
            .map(|(oid, value)| (SnmpOid::new(oid.clone()), SnmpValue::from(value)))
    }

    /// Sends the prepared OIDs and values. Each call issues a new SET operation.
    ///
    /// # Errors
    ///
    /// Returns an error if the SET exchange fails or the agent rejects it.
    pub async fn execute(&self) -> Result<(), SnmpError> {
        self.client.set_wire_values(&self.bindings).await
    }
}
