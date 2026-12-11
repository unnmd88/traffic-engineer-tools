use crate::{
    polling::AttemptConfig,
    snmp::{OperationKind, ScenarioPlan},
};

use super::{PollSchedule, ScenarioSpecError};

/// A validated scenario and the policy for running it in Monitor.
#[derive(Clone, Debug)]
pub struct ScheduledScenario {
    pub(super) plan: ScenarioPlan,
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
        schedule.validate()?;
        if !matches!(plan.kind(), OperationKind::Get | OperationKind::Set) {
            return Err(ScenarioSpecError::UnsupportedSnmpOperation);
        }
        plan.validate_discovery().map_err(Box::new)?;
        Ok(Self {
            plan,
            schedule,
            attempt,
        })
    }

    /// Returns the validated target address.
    pub fn target(&self) -> String {
        self.plan.target().to_string()
    }

    /// Returns the schedule for complete operations.
    pub const fn schedule(&self) -> PollSchedule {
        self.schedule
    }

    /// Returns the policy for attempts within one operation.
    pub const fn attempt(&self) -> AttemptConfig {
        self.attempt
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
