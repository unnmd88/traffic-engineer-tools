use crate::{
    polling::AttemptConfig,
    snmp::{GetPlan, PlannedOperation, ScenarioPlan, SetPlan},
};

use super::{PollSchedule, ScenarioSpecError};

/// A scenario available in the Monitor's built-in catalog.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ScenarioKind {
    /// Periodic SNMP reads.
    SnmpGet,
    /// Periodic SNMP writes.
    SnmpSet,
}

impl ScenarioKind {
    /// All scenarios available for task configuration.
    pub const ALL: &[Self] = &[Self::SnmpGet, Self::SnmpSet];
}

/// A validated scenario that can be assigned to a Monitor task.
#[derive(Clone, Debug)]
pub struct ScheduledScenario {
    pub(super) implementation: ScenarioImplementation,
}

#[derive(Clone, Debug)]
pub(super) enum ScenarioImplementation {
    SnmpGet(SnmpPoll<GetPlan>),
    SnmpSet(SnmpPoll<SetPlan>),
}

#[derive(Clone, Debug)]
pub(super) struct SnmpPoll<P> {
    pub(super) plan: P,
    pub(super) schedule: PollSchedule,
    pub(super) attempt: AttemptConfig,
}

impl ScheduledScenario {
    /// Schedules an SNMP GET or SET plan for repeated execution.
    ///
    /// # Errors
    ///
    /// Returns an error if the schedule is invalid, an SCN is required and
    /// unavailable, or the plan describes a phase operation.
    pub fn snmp(
        plan: ScenarioPlan,
        schedule: PollSchedule,
        attempt: AttemptConfig,
    ) -> Result<Self, ScenarioSpecError> {
        match plan.into_operation() {
            PlannedOperation::Get(plan) => Self::snmp_get(plan, schedule, attempt),
            PlannedOperation::Set(plan) => Self::snmp_set(plan, schedule, attempt),
            PlannedOperation::RequestPhase(_) | PlannedOperation::PhaseCycle(_) => {
                schedule.validate()?;
                Err(ScenarioSpecError::UnsupportedSnmpOperation)
            }
        }
    }

    /// Schedules a typed SNMP GET plan for repeated execution.
    ///
    /// # Errors
    ///
    /// Returns an error if the schedule is invalid or a required SCN is unavailable.
    pub fn snmp_get(
        plan: GetPlan,
        schedule: PollSchedule,
        attempt: AttemptConfig,
    ) -> Result<Self, ScenarioSpecError> {
        schedule.validate()?;
        plan.validate_discovery().map_err(Box::new)?;
        Ok(Self {
            implementation: ScenarioImplementation::SnmpGet(SnmpPoll {
                plan,
                schedule,
                attempt,
            }),
        })
    }

    /// Schedules a typed SNMP SET plan for repeated execution.
    ///
    /// # Errors
    ///
    /// Returns an error if the schedule is invalid or a required SCN is unavailable.
    pub fn snmp_set(
        plan: SetPlan,
        schedule: PollSchedule,
        attempt: AttemptConfig,
    ) -> Result<Self, ScenarioSpecError> {
        schedule.validate()?;
        plan.validate_discovery().map_err(Box::new)?;
        Ok(Self {
            implementation: ScenarioImplementation::SnmpSet(SnmpPoll {
                plan,
                schedule,
                attempt,
            }),
        })
    }

    /// Identifies the selected catalog entry.
    pub const fn kind(&self) -> ScenarioKind {
        match self.implementation {
            ScenarioImplementation::SnmpGet(_) => ScenarioKind::SnmpGet,
            ScenarioImplementation::SnmpSet(_) => ScenarioKind::SnmpSet,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snmp::{ScenarioSpec, SetItemSpec, SnmpValue};
    use tokio::time::Duration;

    #[test]
    fn get_and_set_validate_schedules_independently_of_attempt_budget() {
        let get = ScenarioSpec::get("127.0.0.1", "public", ["1.3.6.1.2.1.1.1.0"]);
        let set = ScenarioSpec::set(
            "127.0.0.1",
            "private",
            [SetItemSpec::new(
                "1.3.6.1.2.1.1.5.0",
                SnmpValue::OctetString(b"test".to_vec()),
            )],
        );
        for duration in [
            Duration::ZERO,
            Duration::from_secs(2),
            Duration::from_secs(3),
        ] {
            for schedule in [
                PollSchedule::FixedRate { period: duration },
                PollSchedule::FixedDelay { delay: duration },
            ] {
                for spec in [get.clone(), set.clone()] {
                    let result = ScheduledScenario::snmp(
                        spec.plan().unwrap(),
                        schedule,
                        AttemptConfig::try_new(Duration::from_secs(1), 1, Duration::from_secs(1))
                            .unwrap(),
                    );
                    if duration.is_zero() {
                        assert!(matches!(
                            result,
                            Err(ScenarioSpecError::ScheduleDurationMustBePositive)
                        ));
                    } else {
                        assert!(result.is_ok());
                    }
                }
            }
        }
    }
}
