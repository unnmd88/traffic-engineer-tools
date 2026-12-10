use std::{net::SocketAddr, time::Duration};

use super::{
    get::{GetDecoder, SnmpGetRequest},
    plan::GetItemsPlan,
    response::SnmpGetSample,
    set::SnmpSetRequest,
    target::SnmpWriteAccess,
};
use crate::snmp::{
    Community, OidValueDisplayFn, SnmpClient, SnmpClientConfig, SnmpError, SnmpOid, Target,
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

/// Executes one GET from its declarative request.
///
/// # Errors
///
/// Returns an error if validation, preparation, or the GET exchange fails.
pub async fn get(request: SnmpGetRequest) -> Result<Vec<SnmpGetSample>, SnmpError> {
    let plan = request.plan()?;
    let prepared = prepare_get(request.target, request.community, plan, request.options).await?;
    prepared.execute().await
}

/// Opens the client and resolves the remaining instance OIDs for a GET item plan.
///
/// Call [PreparedGet::execute] to read the selected OIDs.
///
/// # Errors
///
/// Returns an error if the client cannot be created or SCN discovery or address
/// resolution fails.
pub async fn prepare_get(
    target: Target,
    community: impl Into<Community>,
    plan: GetItemsPlan,
    options: SnmpRequestOptions,
) -> Result<PreparedGet, SnmpError> {
    let discovery = plan.discovery_profile()?;
    tracing::info!("Creating SNMP read client");
    let client = connect(target, community.into(), options).await?;
    let plan = if let Some(profile) = discovery {
        tracing::info!(profile = profile.name(), "Discovering SNMP site identifier");
        let scn = profile.discover_scn(&client).await?;
        plan.with_scn(&scn)?
    } else {
        plan
    };
    Ok(PreparedGet::new(client, plan))
}

/// Opens the client and resolves any remaining OIDs and values for a validated SET.
///
/// Discovery uses the read community when supplied and the write community otherwise.
/// Call [PreparedSet::execute] to send the SET.
///
/// # Errors
///
/// Returns an error if a required client cannot be created, SCN discovery fails,
/// or the resolved address or value is invalid.
pub async fn prepare_set(
    request: SnmpSetRequest,
    options: SnmpRequestOptions,
) -> Result<PreparedSet, SnmpError> {
    let profile = request.target.profile();
    let clients = prepare_write_clients(
        request.target.address(),
        request.access,
        options,
        request.plan.needs_discovery(),
    )
    .await?;
    let items = request
        .plan
        .finish(clients.reader())
        .await?
        .into_iter()
        .enumerate()
        .map(|(pos, (oid, binding))| {
            let value = binding.finish(pos, &oid, profile)?;
            Ok((oid, value))
        })
        .collect::<Result<Vec<_>, SnmpError>>()?;
    Ok(PreparedSet::new(clients.writer, items))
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
    target: SocketAddr,
    access: SnmpWriteAccess,
    options: SnmpRequestOptions,
    needs_reader: bool,
) -> Result<WriteClients, SnmpError> {
    tracing::info!("Creating SNMP write client");
    let writer = connect(target, access.write, options).await?;
    let reader = match access.read {
        Some(community) if needs_reader && community != writer.config().community => {
            tracing::info!("Creating a separate SNMP read client");
            Some(connect(target, community, options).await?)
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
                    GetDecoder::Raw => None,
                    GetDecoder::Profile => object.and_then(|object| object.read?.interpret),
                    GetDecoder::Custom(decoder) => Some(decoder),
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
    oids: Vec<SnmpOid>,
    bindings: Vec<(async_snmp::Oid, async_snmp::Value)>,
}

impl PreparedSet {
    fn new(client: SnmpClient, items: Vec<(SnmpOid, async_snmp::Value)>) -> Self {
        let (oids, bindings) = items
            .into_iter()
            .map(|(oid, value)| {
                let binding = (oid.inner().clone(), value);
                (oid, binding)
            })
            .unzip();
        Self {
            client,
            oids,
            bindings,
        }
    }

    /// Returns the OIDs that will be written, in request order.
    pub fn resolved_oids(&self) -> &[SnmpOid] {
        &self.oids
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
