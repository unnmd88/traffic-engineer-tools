use tokio::time::{Duration, Instant};

use crate::monitor::MonitorId;

const INFO_DEPTH: usize = 64;
const REPORT_INTERVAL: Duration = Duration::from_secs(5);

pub(super) struct QueuePressure {
    warning_depth: usize,
    peak_depth: usize,
    last_report: Option<Instant>,
}

impl QueuePressure {
    pub(super) fn new(warning_depth: usize) -> Self {
        Self {
            warning_depth,
            peak_depth: 0,
            last_report: None,
        }
    }

    pub(super) fn report(&mut self, monitor_id: MonitorId, depth: usize, enqueued_at: Instant) {
        let Some(peak_depth) = self.sample(depth) else {
            return;
        };
        let queue_wait_ms = enqueued_at.elapsed().as_secs_f64() * 1000.0;
        if depth > self.warning_depth {
            tracing::warn!(
                monitor_id = %monitor_id,
                queue_depth = depth,
                warning_depth = self.warning_depth,
                peak_depth,
                queue_wait_ms,
                "ordered monitor queue backlog"
            );
        } else {
            tracing::info!(
                monitor_id = %monitor_id,
                queue_depth = depth,
                peak_depth,
                queue_wait_ms,
                "ordered monitor queue backlog"
            );
        }
    }

    fn sample(&mut self, depth: usize) -> Option<usize> {
        if depth <= INFO_DEPTH.min(self.warning_depth) {
            self.peak_depth = 0;
            self.last_report = None;
            return None;
        }

        let crossed_warning = self.peak_depth <= self.warning_depth && depth > self.warning_depth;
        self.peak_depth = self.peak_depth.max(depth);
        let now = Instant::now();
        if !crossed_warning
            && self
                .last_report
                .is_some_and(|last| now - last < REPORT_INTERVAL)
        {
            return None;
        }

        self.last_report = Some(now);
        Some(self.peak_depth)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn reports_threshold_crossings_and_sustained_pressure() {
        const WARNING_DEPTH: usize = 128;
        let mut pressure = QueuePressure::new(WARNING_DEPTH);
        assert_eq!(pressure.sample(INFO_DEPTH), None);
        assert_eq!(pressure.sample(INFO_DEPTH + 1), Some(INFO_DEPTH + 1));
        assert_eq!(pressure.sample(WARNING_DEPTH), None);
        assert_eq!(pressure.sample(WARNING_DEPTH + 1), Some(WARNING_DEPTH + 1));
        assert_eq!(pressure.sample(WARNING_DEPTH + 2), None);

        tokio::time::advance(REPORT_INTERVAL).await;
        assert_eq!(pressure.sample(WARNING_DEPTH + 1), Some(WARNING_DEPTH + 2));

        assert_eq!(pressure.sample(INFO_DEPTH), None);
        assert_eq!(pressure.sample(INFO_DEPTH + 1), Some(INFO_DEPTH + 1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_low_warning_depth_still_reports_pressure() {
        let mut pressure = QueuePressure::new(8);
        assert_eq!(pressure.sample(8), None);
        assert_eq!(pressure.sample(9), Some(9));
        assert_eq!(pressure.sample(10), None);
        assert_eq!(pressure.sample(8), None);
        assert_eq!(pressure.sample(9), Some(9));
    }
}
