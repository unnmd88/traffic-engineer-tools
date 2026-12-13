use itertools::Either::{Left, Right};

use crate::{
    Scn,
    snmp::{
        PhaseControlError, PhaseCycleError, PlannedOid, ScenarioError, SnmpInputError,
        SnmpPhaseControlSpec, SnmpValue, Target,
        addressing::discovery_profile,
        phase_control::{encode_phase, plan_phase_control},
        phase_cycle::{PlannedPhaseCycle, plan_phase_cycle},
        target::ResolvedTarget,
    },
    stage::Stage,
};

use super::{
    get::{GetPlan, GetRequest},
    set::{SetPlan, SetRequest},
    specifications::{Operation, ScenarioSpec},
};

impl ScenarioSpec {
    /// Validates the scenario and resolves everything possible without network access.
    ///
    /// Any OIDs that still need an SCN can be completed with [ScenarioPlan::with_scn]
    /// or, if the selected profile supports discovery, [ScenarioPlan::prepare].
    ///
    /// # Errors
    ///
    /// Returns an error for invalid input or an unsupported operation for the profile.
    pub fn plan(self) -> Result<ScenarioPlan, ScenarioError> {
        let target = self.target;
        let operation = match self.operation {
            Operation::Get { community, items } => PlannedOperation::Get(
                GetRequest {
                    target,
                    community,
                    items,
                }
                .plan()?,
            ),
            Operation::Set { access, items } => PlannedOperation::Set(
                SetRequest {
                    target,
                    access,
                    items,
                }
                .plan()?,
            ),
            Operation::RequestPhase { access, stage } => {
                let target = target.resolve()?;
                let procedure = plan_phase_control(target.profile)?;
                let value = encode_phase(&procedure, &stage)?;
                let control = SnmpPhaseControlSpec::from_procedure(target, access, procedure)?;
                PlannedOperation::RequestPhase(Box::new(PlannedPhaseRequest {
                    control,
                    stage,
                    value,
                }))
            }
            Operation::PhaseCycle { access, steps } => {
                let target = target.resolve()?;
                let cycle =
                    plan_phase_cycle(target, access, steps).map_err(|error| match error {
                        PhaseCycleError::Preparation(PhaseControlError::InvalidSpec(error)) => {
                            ScenarioError::Input(error)
                        }
                        error => error.into(),
                    })?;
                PlannedOperation::PhaseCycle(Box::new(cycle))
            }
        };
        Ok(ScenarioPlan(operation))
    }
}

/// A scenario validated without network access, with any pending SCN bindings.
#[derive(Debug, Clone)]
pub struct ScenarioPlan(PlannedOperation);

#[derive(Debug, Clone)]
pub(crate) enum PlannedOperation {
    Get(GetPlan),
    Set(SetPlan),
    RequestPhase(Box<PlannedPhaseRequest>),
    PhaseCycle(Box<PlannedPhaseCycle>),
}

#[derive(Debug, Clone)]
pub(crate) struct PlannedPhaseRequest {
    pub(super) control: SnmpPhaseControlSpec,
    pub(super) stage: Stage,
    pub(super) value: SnmpValue,
}

impl ScenarioPlan {
    /// Returns the validated endpoint before network resolution.
    pub const fn target(&self) -> &Target {
        &self.resolved_target().endpoint
    }

    /// Returns the OIDs in item order for GET and SET or procedure order for phases.
    pub fn oids(&self) -> impl Iterator<Item = &PlannedOid> {
        match &self.0 {
            PlannedOperation::Get(plan) => Left(plan.oids()),
            PlannedOperation::Set(plan) => Right(Left(plan.oids())),
            PlannedOperation::RequestPhase(plan) => Right(Right(plan.control.oids())),
            PlannedOperation::PhaseCycle(plan) => Right(Right(plan.control.oids())),
        }
    }

    /// Whether one or more OIDs are waiting for an SCN.
    pub fn needs_scn(&self) -> bool {
        self.oids().any(|oid| oid.pending_scn().is_some())
    }

    /// Whether preparation can discover the SCN for the pending OIDs.
    pub fn can_discover_scn(&self) -> bool {
        self.needs_scn()
            && self
                .resolved_target()
                .profile
                .is_some_and(|profile| profile.supports_scn_discovery())
    }

    /// Completes pending OIDs and any dependent SET values without opening a transport.
    ///
    /// Already resolved OIDs retain their indices.
    ///
    /// # Errors
    ///
    /// Returns an item error if the resulting instance OID or value is invalid.
    pub fn with_scn(self, scn: &Scn) -> Result<Self, SnmpInputError> {
        let operation = match self.0 {
            PlannedOperation::Get(plan) => PlannedOperation::Get(plan.with_scn(scn)?),
            PlannedOperation::Set(plan) => PlannedOperation::Set(plan.with_scn(scn)?),
            PlannedOperation::RequestPhase(mut plan) => {
                plan.control.supply_scn(scn)?;
                PlannedOperation::RequestPhase(plan)
            }
            PlannedOperation::PhaseCycle(mut plan) => {
                plan.control.supply_scn(scn)?;
                PlannedOperation::PhaseCycle(plan)
            }
        };
        Ok(Self(operation))
    }

    /// Checks offline whether preparation can resolve every pending SCN index.
    ///
    /// # Errors
    ///
    /// Returns an item error when a pending OID needs an externally supplied SCN.
    pub fn validate_discovery(&self) -> Result<(), SnmpInputError> {
        discovery_profile(self.resolved_target().profile, self.oids()).map(|_| ())
    }

    pub(crate) fn into_operation(self) -> PlannedOperation {
        self.0
    }

    const fn resolved_target(&self) -> &ResolvedTarget {
        match &self.0 {
            PlannedOperation::Get(plan) => &plan.target,
            PlannedOperation::Set(plan) => &plan.target,
            PlannedOperation::RequestPhase(plan) => &plan.control.target,
            PlannedOperation::PhaseCycle(plan) => &plan.control.target,
        }
    }
}
