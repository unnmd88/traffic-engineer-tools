use crate::{
    polling::AttemptConfig,
    snmp::{GetItemsPlan, SnmpGetRequest, SnmpSetRequest, Target},
};

use super::{PollSchedule, ScenarioSpecError};

#[derive(Clone, Debug)]
#[expect(
    clippy::large_enum_variant,
    reason = "Keep small scenario configurations inline"
)]
pub enum ScenarioSpec {
    SnmpGet(SnmpGetScenarioSpec),
    SnmpSet(SnmpSetScenarioSpec),
}

impl ScenarioSpec {
    /// Builds a repeating SNMP GET scenario from its request, schedule, and attempts.
    pub fn snmp_get(
        request: SnmpGetRequest,
        schedule: PollSchedule,
        attempt: AttemptConfig,
    ) -> Result<Self, ScenarioSpecError> {
        Ok(Self::SnmpGet(SnmpGetScenarioSpec::try_new(request, schedule, attempt)?))
    }

    /// Builds a repeating SNMP SET scenario from its request, schedule, and attempts.
    pub fn snmp_set(
        request: SnmpSetRequest,
        schedule: PollSchedule,
        attempt: AttemptConfig,
    ) -> Result<Self, ScenarioSpecError> {
        Ok(Self::SnmpSet(SnmpSetScenarioSpec::try_new(request, schedule, attempt)?))
    }

    pub fn target(&self) -> String {
        match self {
            Self::SnmpGet(spec) => spec.address.to_string(),
            Self::SnmpSet(spec) => spec.request.target().address().to_string(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct SnmpGetScenarioSpec {
    pub(super) request: SnmpGetRequest,
    pub(super) address: Target,
    pub(super) plan: GetItemsPlan,
    pub(super) schedule: PollSchedule,
    pub(super) attempt: AttemptConfig,
}

impl SnmpGetScenarioSpec {
    pub fn try_new(
        request: SnmpGetRequest,
        schedule: PollSchedule,
        attempt: AttemptConfig,
    ) -> Result<Self, ScenarioSpecError> {
        schedule.validate()?;
        let plan = request.plan().map_err(Box::new)?;
        let address = request.target.clone();
        Ok(Self {
            request,
            address,
            plan,
            schedule,
            attempt,
        })
    }

    pub const fn schedule(&self) -> PollSchedule {
        self.schedule
    }

    pub const fn attempt(&self) -> AttemptConfig {
        self.attempt
    }
}

#[derive(Clone, Debug)]
pub struct SnmpSetScenarioSpec {
    pub(super) request: SnmpSetRequest,
    pub(super) schedule: PollSchedule,
    pub(super) attempt: AttemptConfig,
}

impl SnmpSetScenarioSpec {
    pub fn try_new(
        request: SnmpSetRequest,
        schedule: PollSchedule,
        attempt: AttemptConfig,
    ) -> Result<Self, ScenarioSpecError> {
        schedule.validate()?;
        Ok(Self {
            request,
            schedule,
            attempt,
        })
    }

    pub const fn schedule(&self) -> PollSchedule {
        self.schedule
    }

    pub const fn attempt(&self) -> AttemptConfig {
        self.attempt
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::Duration;

    #[test]
    fn get_and_set_specs_validate_schedules_independently_of_attempt_budget() {
        let get = SnmpGetRequest::new("127.0.0.1", "public", std::iter::empty::<&str>());
        let set = SnmpSetRequest::try_new("127.0.0.1", "private", []).unwrap();
        for duration in [
            Duration::ZERO,
            Duration::from_secs(2),
            Duration::from_secs(3),
        ] {
            for schedule in [
                PollSchedule::FixedRate { period: duration },
                PollSchedule::FixedDelay { delay: duration },
            ] {
                let results = [
                    SnmpGetScenarioSpec::try_new(
                        get.clone(),
                        schedule,
                        AttemptConfig::try_new(Duration::from_secs(1), 1, Duration::from_secs(1))
                            .unwrap(),
                    )
                    .map(|_| ()),
                    SnmpSetScenarioSpec::try_new(
                        set.clone(),
                        schedule,
                        AttemptConfig::try_new(Duration::from_secs(1), 1, Duration::from_secs(1))
                            .unwrap(),
                    )
                    .map(|_| ()),
                ];
                for result in results {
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
