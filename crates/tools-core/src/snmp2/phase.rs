use thiserror::Error;

use crate::{
    snmp::{
        PhaseControlError,
        builders::{stage_to_bitmask, swarco_stage_value},
        ensure_ug405_mode,
    },
    stage::Stage,
};

use super::{
    ParseError, SnmpError, SnmpOid, SnmpValue, Target,
    client::{PrepareError, Session, WriteSession},
    objects::{AddressPlan, Object, definitions::*, plan_object},
    scenarios::{PlanError, RequestPlan},
};

const UTC_CONTROL_MODE: i32 = 3;

type StageEncoder = fn(u32) -> Result<SnmpValue, ParseError>;

#[derive(Debug)]
pub(super) enum PhaseProcedure {
    Direct {
        command: &'static Object,
        encode: StageEncoder,
    },
    Ug405 {
        check_mode: bool,
    },
}

#[derive(Debug, Clone, Copy)]
enum PhaseValue {
    UtcControlMode { verify: bool },
    Takeover,
    Stage,
}

impl PhaseValue {
    fn requires_mode_check(self) -> bool {
        matches!(self, Self::UtcControlMode { verify: true })
    }
}

pub(super) static POTOK_PHASE: PhaseProcedure = PhaseProcedure::Ug405 { check_mode: false };
pub(super) static PEEK_PHASE: PhaseProcedure = PhaseProcedure::Ug405 { check_mode: true };
pub(super) static SWARCO_PHASE: PhaseProcedure = PhaseProcedure::Direct {
    command: &SWARCO_COMMAND,
    encode: |number| {
        if number == 0 {
            return Err(ParseError::new("stage 0 clears the Swarco phase command"));
        }
        swarco_stage_value(number)
    },
};

#[derive(Debug)]
pub(super) struct PhasePlan {
    encode: StageEncoder,
    request: RequestPlan<PhaseValue>,
}

impl PhasePlan {
    pub(super) fn new(target: Target) -> Result<Self, PlanError> {
        let target = target.validate()?;
        let procedure = target
            .profile()
            .and_then(|profile| profile.phase)
            .ok_or(PlanError::UnsupportedPhase)?;

        let (bindings, encode): (Vec<_>, StageEncoder) = match *procedure {
            PhaseProcedure::Direct { command, encode } => {
                (vec![(command, PhaseValue::Stage)], encode)
            }
            PhaseProcedure::Ug405 { check_mode } => (
                vec![
                    (&UTC_OPERATION_MODE, PhaseValue::UtcControlMode { verify: check_mode }),
                    (&UTC_TAKEOVER, PhaseValue::Takeover),
                    (&UTC_FORCE_STAGE, PhaseValue::Stage),
                ],
                |stage| stage_to_bitmask(stage).map(SnmpValue::OctetString),
            ),
        };
        let bindings = bindings
            .into_iter()
            .enumerate()
            .map(|(position, (object, value))| {
                let address = plan_object(object, None, target.scn())
                    .map_err(|source| PlanError::Address { position, source })?;
                Ok((address, value))
            })
            .collect::<Result<_, PlanError>>()?;
        Ok(Self {
            encode,
            request: RequestPlan::new(target, bindings)?,
        })
    }

    pub(super) fn addresses(&self) -> impl ExactSizeIterator<Item = &AddressPlan> {
        self.request.addresses()
    }

    pub(super) fn encode(&self, position: usize, stage: &Stage) -> Result<SnmpValue, PlanError> {
        (self.encode)(stage.number()).map_err(|source| PlanError::Phase { position, source })
    }

    pub(super) async fn prepare(
        self,
        options: &WriteSession,
    ) -> Result<PreparedPhase, PrepareError> {
        let mode_check = self
            .request
            .bindings
            .iter()
            .position(|(_, value)| value.requires_mode_check());
        let options = options.options().retain_reader(mode_check.is_some());
        let (session, bindings) = self.request.prepare(options).await?;
        let mode_oid = mode_check.map(|position| bindings[position].0.clone());
        Ok(PreparedPhase {
            session,
            bindings,
            mode_oid,
        })
    }
}

/// A phase command failed during execution.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum PhaseExecutionError {
    /// The controller's operation mode could not be established.
    #[error("cannot establish the controller operation mode: {0}")]
    OperationMode(#[source] PhaseControlError),
    /// The bindings for the phase command could not be sent or acknowledged.
    #[error(transparent)]
    Command(#[from] SnmpError),
}

pub(super) struct PreparedPhase {
    pub(super) session: Session,
    bindings: Vec<(SnmpOid, PhaseValue)>,
    mode_oid: Option<SnmpOid>,
}

impl PreparedPhase {
    pub(super) fn oids(&self) -> impl ExactSizeIterator<Item = &SnmpOid> {
        self.bindings.iter().map(|(oid, _)| oid)
    }

    pub(super) async fn send(
        &mut self,
        stage_value: &SnmpValue,
    ) -> Result<(), PhaseExecutionError> {
        let writer = &self.session.client;
        if let Some(mode_oid) = &self.mode_oid {
            ensure_ug405_mode(self.session.reader(), writer, mode_oid)
                .await
                .map_err(PhaseExecutionError::OperationMode)?;
        }

        let bindings = self
            .bindings
            .iter()
            .map(|(oid, value)| {
                let value = match value {
                    PhaseValue::UtcControlMode { .. } => SnmpValue::Integer(UTC_CONTROL_MODE),
                    PhaseValue::Takeover => SnmpValue::Integer(1),
                    PhaseValue::Stage => stage_value.clone(),
                };
                (oid.clone(), value)
            })
            .collect::<Vec<_>>();
        writer.set_many(&bindings).await?;
        Ok(())
    }
}
