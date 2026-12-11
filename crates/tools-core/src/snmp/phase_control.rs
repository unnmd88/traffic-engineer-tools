use thiserror::Error;

use crate::stage::Stage;

use super::{
    DeviceProfile, ParseError, ScnSource, SnmpClient, SnmpError, SnmpInputError, SnmpOid,
    SnmpRequestOptions, SnmpTarget, SnmpValue, SnmpWriteAccess, Target,
    registry::device_profiles::PhaseProcedure,
    request::plan::{PlannedOid, discovery_profile, plan_profile_oid},
    request::prepare::{WriteClients, prepare_write_clients},
};

const STANDALONE_MODE: i32 = 1;
const MONITOR_MODE: i32 = 2;
const UTC_CONTROL_MODE: i32 = 3;

/// Target and credentials for requesting a phase via SNMP.
#[derive(Clone, Debug)]
pub struct SnmpPhaseControlSpec {
    target: Target,
    access: SnmpWriteAccess,
    procedure: PhaseProcedure<PlannedOid>,
    discovery: Option<&'static DeviceProfile>,
}

impl SnmpPhaseControlSpec {
    /// Validates and plans phase control without opening a client.
    ///
    /// # Errors
    ///
    /// Returns an error if phase control is unsupported or the OIDs cannot be planned.
    pub fn try_new(target: SnmpTarget, access: SnmpWriteAccess) -> Result<Self, PhaseControlError> {
        let mut procedure = plan_phase_control(target.profile())?;
        let discovery = match target.scn_source() {
            Some(ScnSource::Known(scn)) => {
                for oid in procedure.addresses_mut() {
                    oid.bind_utc_scn(scn)?;
                }
                None
            }
            Some(ScnSource::Discover) => {
                discovery_profile(target.profile(), procedure.addresses())?
            }
            None => {
                if let Some(error) = procedure.addresses().find_map(|oid| {
                    oid.missing_scn("OID requires a known SCN or explicit discovery")
                }) {
                    return Err(error.into());
                }
                None
            }
        };
        Ok(Self {
            target: target.address().into(),
            access,
            procedure,
            discovery,
        })
    }

    pub(super) fn procedure(&self) -> &PhaseProcedure<PlannedOid> {
        &self.procedure
    }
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
    prepare_phase_procedure(spec.target, spec.access, spec.procedure, spec.discovery, options).await
}

pub(super) async fn prepare_phase_procedure(
    target: Target,
    access: SnmpWriteAccess,
    mut procedure: PhaseProcedure<PlannedOid>,
    discovery: Option<&DeviceProfile>,
    options: SnmpRequestOptions,
) -> Result<PreparedPhaseControl, PhaseControlError> {
    let checks_mode = procedure.checks_mode();
    let mut clients =
        prepare_write_clients(target, access, options, checks_mode || discovery.is_some()).await?;
    if let Some(profile) = discovery {
        tracing::info!(profile = profile.name(), "Discovering SNMP site identifier");
        let scn = profile.discover_scn(clients.reader()).await?;
        for oid in procedure.addresses_mut() {
            oid.bind_utc_scn(&scn)?;
        }
    }
    let procedure = procedure.map(PlannedOid::into_oid);
    if !checks_mode {
        clients.reader = None;
    }
    Ok(PreparedPhaseControl { clients, procedure })
}

impl PreparedPhaseControl {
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

async fn ensure_ug405_mode(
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
    let reply = reader.get(operation_mode).await?;
    if &reply.oid != operation_mode {
        return Err(SnmpError::InvalidResponse {
            target: reader.socket_addr(),
            reason: format!("expected response OID {operation_mode}, got {}", reply.oid),
        });
    }
    Ok(reply.value)
}
