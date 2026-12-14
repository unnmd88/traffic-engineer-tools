use std::net::SocketAddr;

use thiserror::Error;

use crate::{Scn, stage::Stage};

use super::{
    DeviceProfile, ParseError, SnmpClient, SnmpError, SnmpInputError, SnmpOid, SnmpRequestOptions,
    SnmpValue, SnmpWriteAccess, TargetSpec,
    addressing::{PlannedOid, discovery_profile, plan_profile_oid},
    registry::device_profiles::PhaseProcedure,
    site_id::discover_scn,
    target::ResolvedTarget,
    transport::{WriteClients, prepare_write_clients},
};

const STANDALONE_MODE: i32 = 1;
const MONITOR_MODE: i32 = 2;
const UTC_CONTROL_MODE: i32 = 3;

/// Target and credentials for requesting a phase via SNMP.
#[derive(Clone, Debug)]
pub struct SnmpPhaseControlSpec {
    pub(super) target: ResolvedTarget,
    access: SnmpWriteAccess,
    procedure: PhaseProcedure<PlannedOid>,
}

impl SnmpPhaseControlSpec {
    /// Validates and plans phase control without opening a client.
    ///
    /// # Errors
    ///
    /// Returns an error if phase control is unsupported or the OIDs cannot be planned.
    pub fn try_new(target: TargetSpec, access: SnmpWriteAccess) -> Result<Self, PhaseControlError> {
        let target = target.resolve()?;
        let procedure = plan_phase_control(target.profile)?;
        let spec = Self::from_procedure(target, access, procedure)?;
        spec.discovery_profile()?;
        Ok(spec)
    }

    pub(super) fn from_procedure(
        target: ResolvedTarget,
        access: SnmpWriteAccess,
        mut procedure: PhaseProcedure<PlannedOid>,
    ) -> Result<Self, SnmpInputError> {
        if let Some(scn) = &target.scn {
            bind_phase_scn(&mut procedure, scn)?;
        }
        Ok(Self {
            target,
            access,
            procedure,
        })
    }

    pub(super) fn oids(&self) -> impl Iterator<Item = &PlannedOid> {
        self.procedure.addresses()
    }

    pub(super) fn supply_scn(&mut self, scn: &Scn) -> Result<(), SnmpInputError> {
        if self.oids().any(|oid| oid.pending_scn().is_some()) {
            bind_phase_scn(&mut self.procedure, scn)?;
            self.target.scn = Some(scn.clone());
        }
        Ok(())
    }

    pub(super) fn discovery_profile(
        &self,
    ) -> Result<Option<&'static DeviceProfile>, SnmpInputError> {
        discovery_profile(self.target.profile, self.oids())
    }

    pub(super) async fn prepare(
        mut self,
        discovery: Option<&DeviceProfile>,
        options: SnmpRequestOptions,
    ) -> Result<(PreparedPhaseControl, Option<Scn>), PhaseControlError> {
        let checks_mode = self.procedure.checks_mode();
        let mut clients = prepare_write_clients(
            self.target.endpoint,
            self.access,
            options,
            checks_mode || discovery.is_some(),
        )
        .await?;
        let discovered_scn = discover_scn(discovery, clients.reader()).await?;
        if let Some(scn) = &discovered_scn {
            bind_phase_scn(&mut self.procedure, scn)?;
        }
        let procedure = self.procedure.map(PlannedOid::into_oid);
        if !checks_mode {
            clients.reader = None;
        }
        Ok((PreparedPhaseControl { clients, procedure }, self.target.scn.or(discovered_scn)))
    }
}

fn bind_phase_scn(
    procedure: &mut PhaseProcedure<PlannedOid>,
    scn: &Scn,
) -> Result<(), SnmpInputError> {
    for oid in procedure.addresses_mut() {
        oid.bind_utc_scn(scn)?;
    }
    Ok(())
}

pub(super) fn plan_phase_control(
    profile: Option<&DeviceProfile>,
) -> Result<PhaseProcedure<PlannedOid>, PhaseControlError> {
    let profile = profile.ok_or(PhaseControlError::MissingProfile)?;
    let procedure = profile
        .phase_control
        .ok_or(PhaseControlError::UnsupportedProfile(profile.name()))?;
    Ok(procedure.try_map(|position, role, object| plan_profile_oid(object, role, position))?)
}

pub(super) fn encode_phase<T>(
    procedure: &PhaseProcedure<T>,
    stage: &Stage,
) -> Result<SnmpValue, PhaseControlError> {
    procedure
        .encode_stage(stage.number())
        .map_err(PhaseControlError::InvalidStage)
}

/// A prepared connection to a controller with the OIDs for requesting a phase.
#[derive(derive_more::Debug)]
pub struct PreparedPhaseControl {
    #[debug(skip)]
    clients: WriteClients,
    procedure: PhaseProcedure<SnmpOid>,
}

/// An error while preparing or requesting a phase.
#[derive(Debug, Clone, Error)]
#[non_exhaustive]
pub enum PhaseControlError {
    /// Phase control requires a selected device profile.
    #[error("requesting a phase requires an SNMP profile")]
    MissingProfile,
    /// The profile has no phase request procedure.
    #[error("requesting a phase is unsupported for SNMP profile {0}")]
    UnsupportedProfile(&'static str),
    /// A required OID or SCN source could not be planned.
    #[error("invalid SNMP phase-control specification: {0}")]
    InvalidSpec(#[from] SnmpInputError),
    /// The clients or instance OIDs could not be prepared.
    #[error("cannot prepare SNMP phase control: {0}")]
    Preparation(#[from] SnmpError),
    /// The phase cannot be encoded for this profile.
    #[error("cannot encode requested phase: {0}")]
    InvalidStage(#[source] ParseError),
    /// The initial GET for the operation mode failed.
    #[error("cannot read controller operation mode: {0}")]
    ReadOperationMode(#[source] SnmpError),
    /// The controller reported a mode outside the profile's supported values.
    #[error("unexpected controller operation mode: {0}")]
    UnexpectedOperationMode(SnmpValue),
    /// The SET that requests monitor mode failed.
    #[error("cannot request controller monitor mode: {0}")]
    RequestMonitorMode(#[source] SnmpError),
    /// The GET that verifies the switch to monitor mode failed.
    #[error("cannot read controller operation mode after requesting monitor mode: {0}")]
    ReadMonitorMode(#[source] SnmpError),
    /// The controller reported a value other than monitor mode after the switch.
    #[error("controller did not confirm monitor mode (2); reported {0}")]
    MonitorModeNotConfirmed(SnmpValue),
    /// The SET carrying the requested phase failed.
    #[error("cannot send phase request: {0}")]
    RequestPhase(#[source] SnmpError),
}

/// Prepares phase requests for a Peek UG405, Potok UG405, or Swarco controller.
///
/// Preparation resolves the instance OIDs using the selected SCN policy.
/// Call [`PreparedPhaseControl::request_phase`] to send a command.
///
/// # Errors
///
/// Returns an error if the clients or OIDs cannot be prepared, or SCN discovery fails.
pub async fn prepare_phase_control(
    spec: SnmpPhaseControlSpec,
    options: SnmpRequestOptions,
) -> Result<PreparedPhaseControl, PhaseControlError> {
    let discovery = spec.discovery_profile()?;
    spec.prepare(discovery, options)
        .await
        .map(|(control, _)| control)
}

impl PreparedPhaseControl {
    pub(super) fn peer_addr(&self) -> SocketAddr {
        self.clients.writer.socket_addr()
    }

    pub(super) fn oids(&self) -> impl Iterator<Item = &SnmpOid> {
        self.procedure.addresses()
    }

    /// Requests a phase and waits for the SNMP acknowledgement of the command.
    ///
    /// UG405 encodes phases 1 through 64. Peek also checks the controller's
    /// operation mode and verifies entry into monitor mode if the controller
    /// was in standalone mode. Swarco uses the existing ITC-2 phase command
    /// encoding for phases 1 through 8, where phases 1 and 8 both encode as 1.
    /// A successful response acknowledges the request. Confirmation of the
    /// active phase requires a separate read.
    ///
    /// # Errors
    ///
    /// Returns an error if the phase is invalid, an SNMP exchange fails, or the
    /// controller reports an unexpected mode. A failed or cancelled call may
    /// have already changed the controller's state.
    pub async fn request_phase(&mut self, stage: &Stage) -> Result<(), PhaseControlError> {
        let value = encode_phase(&self.procedure, stage)?;
        self.send_phase(value).await
    }

    pub(super) async fn send_phase(&mut self, value: SnmpValue) -> Result<(), PhaseControlError> {
        let writer = &self.clients.writer;
        let result = match &self.procedure {
            PhaseProcedure::Direct { command, .. } => {
                writer.set_many(&[(command.clone(), value)]).await
            }
            PhaseProcedure::Ug405 {
                command,
                operation_mode,
                take_over,
                check_operation_mode,
            } => {
                if *check_operation_mode {
                    ensure_ug405_mode(self.clients.reader(), writer, operation_mode).await?;
                }
                writer
                    .set_many(&[
                        (operation_mode.clone(), SnmpValue::Integer(UTC_CONTROL_MODE)),
                        (take_over.clone(), SnmpValue::Integer(1)),
                        (command.clone(), value),
                    ])
                    .await
            }
        };
        result.map_err(PhaseControlError::RequestPhase)
    }
}

pub(crate) async fn ensure_ug405_mode(
    reader: &SnmpClient,
    writer: &SnmpClient,
    operation_mode: &SnmpOid,
) -> Result<(), PhaseControlError> {
    let mode = read_operation_mode(reader, operation_mode)
        .await
        .map_err(PhaseControlError::ReadOperationMode)?;
    match mode.as_i32() {
        Some(STANDALONE_MODE) => {
            writer
                .set_many(&[(operation_mode.clone(), SnmpValue::Integer(MONITOR_MODE))])
                .await
                .map_err(PhaseControlError::RequestMonitorMode)?;
            let mode = read_operation_mode(reader, operation_mode)
                .await
                .map_err(PhaseControlError::ReadMonitorMode)?;
            if mode.as_i32() != Some(MONITOR_MODE) {
                return Err(PhaseControlError::MonitorModeNotConfirmed(mode));
            }
        }
        Some(MONITOR_MODE | UTC_CONTROL_MODE) => {}
        _ => return Err(PhaseControlError::UnexpectedOperationMode(mode)),
    }
    Ok(())
}

async fn read_operation_mode(
    reader: &SnmpClient,
    operation_mode: &SnmpOid,
) -> Result<SnmpValue, SnmpError> {
    Ok(reader.get(operation_mode).await?.value)
}
