use std::time::Duration;

pub(super) const EXECUTION_FAILURE_LIMIT: u32 = 3;
pub(super) const EXECUTION_RESTART_DELAY: Duration = Duration::from_secs(1);
pub(super) const EXECUTION_RECOVERY_RUNS: u64 = 3;

/// Exponential backoff for retries after failed scenario preparation.
pub struct RestartPolicy {
    backoff_base: Duration,
    backoff_max: Duration,
}

impl Default for RestartPolicy {
    fn default() -> Self {
        Self {
            backoff_base: Duration::from_secs(1),
            backoff_max: Duration::from_secs(60),
        }
    }
}

impl RestartPolicy {
    pub fn delay(&self, attempt: u32) -> Duration {
        let shift = attempt.saturating_sub(1).min(6);
        self.backoff_base
            .saturating_mul(1u32 << shift)
            .min(self.backoff_max)
    }
}
