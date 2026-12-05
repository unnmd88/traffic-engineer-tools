use std::net::SocketAddr;

use thiserror::Error;

use crate::stage::Stage;

use super::{
    Community, ParseError, SnmpClient, SnmpError, SnmpOid, SnmpProfile, SnmpRequestOptions,
    SnmpValue,
    builders::{stage_to_bitmask, swarco_stage_value},
    prepare::{connect, read_client},
    registry::device_profiles::{
        SWARCO_PHASE_COMMAND, UG405_FORCE_STAGE, UG405_MODE, UG405_TAKE_OVER,
    },
    resolve::{resolve_object, scn_oid_suffix},
};

const STANDALONE_MODE: i32 = 1;
const MONITOR_MODE: i32 = 2;
const UTC_CONTROL_MODE: i32 = 3;

/// Target and credentials for requesting a phase via SNMP.
#[derive(Clone, derive_more::Debug)]
pub struct SnmpPhaseControlSpec {
    target: SocketAddr,
    profile: SnmpProfile,
    #[debug(skip)]
    write_community: Community,
    #[debug(skip)]
    read_community: Option<Community>,
}

impl SnmpPhaseControlSpec {
    /// Creates a specification using the supplied community for both reads and writes.
    pub const fn new(target: SocketAddr, profile: SnmpProfile, write_community: Community) -> Self {
        Self {
            target,
            profile,
            write_community,
            read_community: None,
        }
    }

    /// Uses a different community for discovery and operation-mode reads.
    #[must_use]
    pub fn with_read_community(mut self, community: Community) -> Self {
        self.read_community = Some(community);
        self
    }
}

/// A prepared connection to a controller with the OIDs for requesting a phase.
#[derive(derive_more::Debug)]
pub struct PreparedPhaseControl {
    #[debug(skip)]
    writer: SnmpClient,
    command: SnmpOid,
    request: PhaseRequest,
}

#[derive(Debug)]
enum PhaseRequest {
    Swarco,
    Ug405(Box<Ug405PhaseRequest>),
}

#[derive(derive_more::Debug)]
struct Ug405PhaseRequest {
    operation_mode: SnmpOid,
    take_over: SnmpOid,
    #[debug(skip)]
    peek_reader: Option<SnmpClient>,
}

/// An error while preparing or requesting a phase.
#[derive(Debug, Clone, Error)]
#[non_exhaustive]
pub enum PhaseControlError {
    /// The profile has no phase request procedure.
    #[error("requesting a phase is unsupported for SNMP profile {0}")]
    UnsupportedProfile(SnmpProfile),
    /// The clients or instance OIDs could not be prepared.
    #[error("cannot prepare SNMP phase control: {0}")]
    Preparation(#[from] SnmpError),
    /// The controller's site identifier could not be discovered.
    #[error("cannot discover SCN for SNMP phase control: {0}")]
    DiscoverScn(#[source] SnmpError),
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
/// Preparation resolves the instance OIDs and discovers the SCN once for UG405
/// profiles. Call [`PreparedPhaseControl::request_phase`] to send a command.
///
/// # Errors
///
/// Returns an error if the profile is unsupported, the clients or OIDs
/// cannot be prepared, or SCN discovery fails.
pub async fn prepare_phase_control(
    spec: SnmpPhaseControlSpec,
    options: SnmpRequestOptions,
) -> Result<PreparedPhaseControl, PhaseControlError> {
    let SnmpPhaseControlSpec {
        target,
        profile,
        write_community,
        read_community,
    } = spec;
    tracing::info!(%target, %profile, "Preparing SNMP phase control");
    let (writer, command, request) = match profile {
        SnmpProfile::Swarco => {
            let writer = connect(target.ip(), target.port(), write_community, options).await?;
            let command = resolve_object(&SWARCO_PHASE_COMMAND, None)?;
            (writer, command, PhaseRequest::Swarco)
        }
        SnmpProfile::PotokUg405 | SnmpProfile::PeekUg405 => {
            let writer = connect(target.ip(), target.port(), write_community, options).await?;
            let reader = read_client(&writer, read_community).await?;
            tracing::info!(%target, %profile, "Discovering SNMP site identifier");
            let scn = profile
                .discover_scn(&reader)
                .await
                .map_err(PhaseControlError::DiscoverScn)?;
            let suffix = scn_oid_suffix(profile, &scn)?;
            let command = resolve_object(&UG405_FORCE_STAGE, Some(&suffix))?;
            let request = Ug405PhaseRequest {
                operation_mode: resolve_object(&UG405_MODE, None)?,
                take_over: resolve_object(&UG405_TAKE_OVER, Some(&suffix))?,
                peek_reader: (profile == SnmpProfile::PeekUg405).then_some(reader),
            };
            (writer, command, PhaseRequest::Ug405(Box::new(request)))
        }
        _ => return Err(PhaseControlError::UnsupportedProfile(profile)),
    };
    Ok(PreparedPhaseControl {
        writer,
        command,
        request,
    })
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
        let stage = stage.number();
        let result = match &self.request {
            PhaseRequest::Swarco => {
                if stage == 0 {
                    return Err(PhaseControlError::InvalidStage(ParseError::InvalidValue {
                        value: stage.to_string(),
                        reason: "stage 0 clears the Swarco phase command".to_string(),
                    }));
                }
                let value = swarco_stage_value(stage).map_err(PhaseControlError::InvalidStage)?;
                self.writer.set_many(&[(self.command.clone(), value)]).await
            }
            PhaseRequest::Ug405(request) => {
                let Ug405PhaseRequest {
                    operation_mode,
                    take_over,
                    peek_reader,
                } = request.as_ref();
                let mask = stage_to_bitmask(stage).map_err(PhaseControlError::InvalidStage)?;
                if let Some(reader) = peek_reader {
                    check_peek_mode(reader, &self.writer, operation_mode).await?;
                }
                self.writer
                    .set_many(&[
                        (operation_mode.clone(), SnmpValue::Integer(UTC_CONTROL_MODE)),
                        (take_over.clone(), SnmpValue::Integer(1)),
                        (self.command.clone(), SnmpValue::OctetString(mask)),
                    ])
                    .await
            }
        };
        result.map_err(PhaseControlError::RequestPhase)
    }
}

async fn check_peek_mode(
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
        return Err(SnmpError::Internal(format!(
            "expected operation mode OID {operation_mode}, got {}",
            reply.oid
        )));
    }
    Ok(reply.value)
}
