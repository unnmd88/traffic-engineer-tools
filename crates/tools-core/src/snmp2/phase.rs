use crate::{
    snmp::builders::{stage_to_bitmask, swarco_stage_value},
    stage::Stage,
};

use super::{
    ParseError, SnmpError, SnmpOid, SnmpValue, Target,
    client::{PrepareError, Session, WriteSession},
    objects::{AddressPlan, Object, definitions::*, plan_object},
    scenarios::{PlanError, RequestPlan},
};

#[derive(Debug)]
pub(super) struct PhaseProcedure {
    bindings: &'static [(&'static Object, PhaseValue)],
    encode: fn(u32) -> Result<SnmpValue, ParseError>,
}

#[derive(Debug, Clone, Copy)]
enum PhaseValue {
    Integer(i32),
    RequestedStage,
}

pub(super) static POTOK_PHASE: PhaseProcedure = PhaseProcedure {
    bindings: &[
        (&UTC_OPERATION_MODE, PhaseValue::Integer(3)),
        (&UTC_TAKEOVER, PhaseValue::Integer(1)),
        (&UTC_FORCE_STAGE, PhaseValue::RequestedStage),
    ],
    encode: |number| stage_to_bitmask(number).map(SnmpValue::OctetString),
};

pub(super) static SWARCO_PHASE: PhaseProcedure = PhaseProcedure {
    bindings: &[(&SWARCO_COMMAND, PhaseValue::RequestedStage)],
    encode: |number| {
        if number == 0 {
            return Err(ParseError::new("stage 0 clears the Swarco phase command"));
        }
        swarco_stage_value(number)
    },
};

#[derive(Debug)]
pub(super) struct PhasePlan {
    encode: fn(u32) -> Result<SnmpValue, ParseError>,
    request: RequestPlan<PhaseValue>,
}

impl PhasePlan {
    pub(super) fn new(target: Target) -> Result<Self, PlanError> {
        let target = target.validate()?;
        let procedure = target
            .profile()
            .and_then(|profile| profile.phase)
            .ok_or(PlanError::UnsupportedPhase)?;
        let bindings = procedure
            .bindings
            .iter()
            .enumerate()
            .map(|(position, &(object, value))| {
                let address = plan_object(object, None, target.scn())
                    .map_err(|source| PlanError::Address { position, source })?;
                Ok((address, value))
            })
            .collect::<Result<_, PlanError>>()?;
        Ok(Self {
            encode: procedure.encode,
            request: RequestPlan { target, bindings },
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
        let (session, bindings) = self.request.prepare(options.options()).await?;
        Ok(PreparedPhase { session, bindings })
    }
}

pub(super) struct PreparedPhase {
    pub(super) session: Session,
    bindings: Vec<(SnmpOid, PhaseValue)>,
}

impl PreparedPhase {
    pub(super) fn oids(&self) -> impl ExactSizeIterator<Item = &SnmpOid> {
        self.bindings.iter().map(|(oid, _)| oid)
    }

    pub(super) async fn send(&mut self, stage_value: &SnmpValue) -> Result<(), SnmpError> {
        let bindings = self
            .bindings
            .iter()
            .map(|(oid, value)| {
                let value = match value {
                    PhaseValue::Integer(value) => SnmpValue::Integer(*value),
                    PhaseValue::RequestedStage => stage_value.clone(),
                };
                (oid.clone(), value)
            })
            .collect::<Vec<_>>();
        self.session.client.set_many(&bindings).await
    }
}
