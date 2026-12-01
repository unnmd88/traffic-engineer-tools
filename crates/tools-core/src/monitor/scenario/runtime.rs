use std::{net::IpAddr, panic::AssertUnwindSafe};

use futures_util::FutureExt;
use tokio::{
    sync::watch,
    time::{Duration, Instant},
};

use crate::{
    monitor::{
        OperationContext, OperationId, RunLimit, SpecRevision, TaskProgress,
        channel::ChannelSender, task::TaskId,
    },
    polling::{AttemptConfig, AttemptError, PollProgress, PollReport, Pollable, poll_observed},
    snmp::{SnmpClient, SnmpClientConfig, SnmpError, community::Community},
};

use super::{
    Generation, ScenarioBuildError, ScenarioExecution, ScenarioExecutionError, ScenarioSpec,
    schedule::PollTimer,
};

#[derive(Clone, Copy, Debug)]
pub(in crate::monitor) struct ScenarioContext {
    pub task_id: TaskId,
    pub generation: Generation,
    pub revision: SpecRevision,
}

impl ScenarioContext {
    pub(super) fn update(self, data: UpdateData) -> ScenarioUpdate {
        ScenarioUpdate {
            task_id: self.task_id,
            generation: self.generation,
            data,
        }
    }
}

pub(in crate::monitor) enum RunBudget {
    Unlimited,
    Remaining(u64),
}

impl RunBudget {
    pub(in crate::monitor) const fn new(limit: RunLimit, completed_runs: u64) -> Self {
        match limit {
            RunLimit::Unlimited => Self::Unlimited,
            RunLimit::Runs(limit) => Self::Remaining(limit.get().saturating_sub(completed_runs)),
        }
    }

    pub(in crate::monitor) const fn is_exhausted(&self) -> bool {
        matches!(self, Self::Remaining(0))
    }

    pub(super) fn record_finished_run(&mut self) -> bool {
        if let Self::Remaining(remaining) = self {
            *remaining -= 1;
        }
        self.is_exhausted()
    }
}

/// The outcome returned after the local scenario future has released its resources.
pub(in crate::monitor) enum ScenarioExit {
    /// Carries the final counted run at the limit, or no run for independent scenario completion.
    Completed(Option<ScenarioExecution>),
    PreparationFailed(Box<ScenarioBuildError>),
    ExecutionFailed(Box<ScenarioExecutionError>, ScenarioExecution),
    Panicked {
        stage: super::PanicStage,
        reason: String,
    },
    Cancelled,
}

impl ScenarioExit {
    pub(super) fn build_failed(error: ScenarioBuildError) -> Self {
        match error {
            ScenarioBuildError::Panicked(reason) => {
                Self::panicked(super::PanicStage::Build, reason)
            }
            error => Self::PreparationFailed(Box::new(error)),
        }
    }

    pub(super) fn panicked(stage: super::PanicStage, reason: String) -> Self {
        Self::Panicked { stage, reason }
    }
}

pub(in crate::monitor) struct ScenarioChannels<M> {
    pub reports: ChannelSender<M>,
    pub mode: watch::Receiver<RunMode>,
}

/// Keeps a finished operation until the channel has accepted it, including across cancellation.
pub(super) struct RunReports<M> {
    pub(super) sender: ChannelSender<M>,
    pending: Option<ScenarioExecution>,
}

impl<M: From<ScenarioUpdate>> RunReports<M> {
    pub(super) async fn finished(
        &mut self,
        context: ScenarioContext,
        execution: ScenarioExecution,
    ) -> bool {
        self.pending = Some(execution);
        self.flush(context).await
    }

    async fn flush(&mut self, context: ScenarioContext) -> bool {
        if self.pending.is_none() {
            return true;
        }
        let Ok(permit) = self.sender.reserve().await else {
            return false;
        };
        let execution = self
            .pending
            .take()
            .expect("pending result owns the reserved slot");
        permit.send(context.update(UpdateData::RunFinished(execution)).into());
        true
    }
}

pub(in crate::monitor) async fn execute<M: From<ScenarioUpdate>>(
    spec: ScenarioSpec,
    context: ScenarioContext,
    budget: RunBudget,
    channels: ScenarioChannels<M>,
    stop: impl std::future::Future<Output = ()>,
) -> ScenarioExit {
    let mut reports = RunReports {
        sender: channels.reports,
        pending: None,
    };
    let execution = async {
        match spec {
            ScenarioSpec::SnmpGet(spec) => {
                super::impls::repeat_snmp_get::run(
                    spec,
                    context,
                    budget,
                    &mut reports,
                    channels.mode,
                )
                .await
            }
            ScenarioSpec::SnmpSet(spec) => {
                super::impls::repeat_snmp_set::run(
                    spec,
                    context,
                    budget,
                    &mut reports,
                    channels.mode,
                )
                .await
            }
        }
    };
    let exit = tokio::select! {
        biased;
        () = stop => ScenarioExit::Cancelled,
        outcome = AssertUnwindSafe(execution).catch_unwind() => outcome.unwrap_or_else(|panic|
            ScenarioExit::panicked(super::PanicStage::Runtime, panic_message(panic.as_ref()))),
    };
    reports.flush(context).await;
    exit
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::monitor) enum RunMode {
    Running,
    Paused,
}

/// Waits for the next scheduled operation, applying requested modes between operations.
pub(super) async fn wait_for_next_operation<M: From<ScenarioUpdate>>(
    timer: &mut PollTimer,
    mode_rx: &mut watch::Receiver<RunMode>,
    report_tx: &ChannelSender<M>,
    context: ScenarioContext,
) -> bool {
    let mut applied_mode = RunMode::Running;
    loop {
        let requested_mode = *mode_rx.borrow_and_update();
        if requested_mode != applied_mode {
            applied_mode = requested_mode;
            let data = match applied_mode {
                RunMode::Running => {
                    timer.resume(Instant::now());
                    UpdateData::Resumed
                }
                RunMode::Paused => UpdateData::Paused,
            };
            if report_tx.send(context.update(data)).await.is_err() {
                return false;
            }
            continue;
        }
        tokio::select! {
            biased;
            () = report_tx.closed() => return false,
            change = mode_rx.changed() => {
                if change.is_err() {
                    return false;
                }
            }
            () = timer.wait_next(), if applied_mode == RunMode::Running => return true,
        }
    }
}

/// Messages a scenario can send while its execution is still live.
pub(in crate::monitor) struct ScenarioUpdate {
    pub task_id: TaskId,
    pub generation: Generation,
    pub data: UpdateData,
}

pub(in crate::monitor) enum UpdateData {
    Progress(TaskProgress),
    Built,
    OperationStarted(Box<crate::monitor::OperationStarted>),
    RunFinished(ScenarioExecution),
    Paused,
    Resumed,
}

pub(super) struct Operations<M> {
    task_id: TaskId,
    generation: Generation,
    revision: SpecRevision,
    next_id: u64,
    report_tx: ChannelSender<M>,
}

impl<M: From<ScenarioUpdate>> Operations<M> {
    pub(super) fn new(
        task_id: TaskId,
        generation: Generation,
        revision: SpecRevision,
        report_tx: ChannelSender<M>,
    ) -> Self {
        Self {
            task_id,
            generation,
            revision,
            next_id: 0,
            report_tx,
        }
    }

    pub(super) async fn poll<A: Pollable>(
        &mut self,
        config: &AttemptConfig,
        adapter: &A,
        purpose: &str,
    ) -> Option<(OperationContext, PollReport<A::Output, A::Error>)> {
        let permit = self.report_tx.reserve_while_running().ok()?;
        let context =
            OperationContext::new(OperationId::new(self.next_id), self.generation, self.revision);
        self.next_id += 1;
        let mut start = Some((permit, purpose.to_string()));
        let report = poll_observed(config, adapter, |progress| {
            if let PollProgress::Started { at } = progress
                && let Some((permit, purpose)) = start.take()
            {
                permit.send(
                    ScenarioUpdate {
                        task_id: self.task_id,
                        generation: self.generation,
                        data: UpdateData::OperationStarted(Box::new(
                            crate::monitor::OperationStarted {
                                context,
                                purpose,
                                started_at: at,
                                config: *config,
                            },
                        )),
                    }
                    .into(),
                );
            }
        })
        .await;
        Some((context, report))
    }
}

pub(super) async fn connect(
    host: IpAddr,
    port: u16,
    community: Community,
    attempt: AttemptConfig,
) -> Result<SnmpClient, ScenarioBuildError> {
    let config = SnmpClientConfig {
        target: host,
        port,
        community,
        timeout: transport_timeout(&attempt),
        retries: 0,
        retry_delay: Duration::ZERO,
    };
    SnmpClient::new(config)
        .await
        .map_err(ScenarioBuildError::from)
}

pub(super) fn transport_timeout(attempt: &AttemptConfig) -> Duration {
    attempt.timeout().saturating_add(Duration::from_secs(1))
}

pub(super) fn build_timeout(attempt: &AttemptConfig) -> Duration {
    transport_timeout(attempt).saturating_mul(2)
}

pub(super) fn classify_error(error: SnmpError) -> AttemptError<SnmpError> {
    match error {
        SnmpError::Network { .. } | SnmpError::Timeout { .. } => AttemptError::Retryable(error),
        _ => AttemptError::NonRetryable(error),
    }
}

/// An error response from the device is a negative result of the request.
pub(super) fn fatal_request_error<T>(
    report: &PollReport<T, SnmpError>,
) -> Option<ScenarioExecutionError> {
    report
        .non_retryable_error()
        .filter(|error| !matches!(error, SnmpError::Protocol { .. }))
        .cloned()
        .map(ScenarioExecutionError::from)
}

pub(super) fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|message| (*message).to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".to_string())
}

#[cfg(test)]
mod tests {
    use std::{collections::VecDeque, sync::Mutex};

    use async_trait::async_trait;
    use tokio::{sync::mpsc, time::sleep};

    use super::*;
    use crate::polling::{AttemptOutcome, PollOutcome};

    struct Step {
        elapsed: Duration,
        result: Result<u32, AttemptError<SnmpError>>,
    }

    struct Scripted(Mutex<VecDeque<Step>>);

    #[async_trait]
    impl Pollable for Scripted {
        type Output = u32;
        type Error = SnmpError;

        async fn poll(&self) -> Result<u32, AttemptError<SnmpError>> {
            let step = self
                .0
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected attempt");
            sleep(step.elapsed).await;
            step.result
        }
    }

    #[tokio::test(start_paused = true)]
    async fn operations_publish_one_start_for_all_attempts_with_exact_report_timing() {
        let generation = Generation::first().next();
        let revision = SpecRevision::new(7);
        let config =
            AttemptConfig::try_new(Duration::from_millis(100), 1, Duration::from_millis(10))
                .unwrap();
        let (tx, mut rx) = mpsc::channel::<ScenarioUpdate>(8);
        let mut operations =
            Operations::new(TaskId(5), generation, revision, ChannelSender::for_test(tx));
        let adapter = Scripted(Mutex::new(VecDeque::from([
            Step {
                elapsed: Duration::from_secs(1),
                result: Ok(1),
            },
            Step {
                elapsed: Duration::from_millis(5),
                result: Ok(2),
            },
            Step {
                elapsed: Duration::from_millis(1),
                result: Err(AttemptError::NonRetryable(SnmpError::InvalidOid(
                    "bad oid".to_string(),
                ))),
            },
        ])));
        let running = tokio::spawn(async move {
            let first = operations
                .poll(&config, &adapter, "Read state")
                .await
                .unwrap();
            let second = operations
                .poll(&config, &adapter, "Read state")
                .await
                .unwrap();
            (first, second)
        });
        let ScenarioUpdate {
            task_id,
            generation: actual_generation,
            data,
        } = rx.recv().await.unwrap();
        let UpdateData::OperationStarted(first_start) = data else {
            panic!("expected operation start");
        };
        assert!(!running.is_finished());
        assert_eq!(task_id, TaskId(5));
        assert_eq!(actual_generation, generation);
        assert_eq!(
            first_start.context,
            OperationContext::new(OperationId::new(0), generation, revision)
        );
        assert_eq!(first_start.purpose, "Read state");
        assert_eq!(first_start.config, config);
        let ((first_context, first), (second_context, second)) = running.await.unwrap();
        assert_eq!(first_context, first_start.context);
        assert_eq!(first.started_at, first_start.started_at);
        assert_eq!(first.attempts.len(), 2);
        assert_eq!(first.attempts[0].outcome, AttemptOutcome::TimedOut);
        assert_eq!(first.outcome, PollOutcome::Succeeded(2));
        assert_eq!(first.elapsed, Duration::from_millis(115));
        let UpdateData::OperationStarted(second_start) = rx.recv().await.unwrap().data else {
            panic!("expected second operation start");
        };
        assert_eq!(second_start.context, second_context);
        assert_eq!(
            second_start.context,
            OperationContext::new(OperationId::new(1), generation, revision)
        );
        assert_eq!(second.started_at, second_start.started_at);
        assert_eq!(second.outcome, PollOutcome::NonRetryableFailure);
        assert!(
            matches!(second.non_retryable_error(), Some(SnmpError::InvalidOid(value)) if value == "bad oid")
        );
        assert!(rx.recv().await.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn exhausted_attempts_remain_one_operation_and_new_runs_restart_numbering() {
        let config = AttemptConfig::try_new(Duration::from_millis(10), 1, Duration::ZERO).unwrap();
        for generation in [Generation::first(), Generation::first().next()] {
            let (tx, mut rx) = mpsc::channel::<ScenarioUpdate>(8);
            let mut operations = Operations::new(
                TaskId(5),
                generation,
                SpecRevision::new(1),
                ChannelSender::for_test(tx),
            );
            let adapter = Scripted(Mutex::new(VecDeque::from([
                Step {
                    elapsed: Duration::from_secs(1),
                    result: Ok(1),
                },
                Step {
                    elapsed: Duration::from_secs(1),
                    result: Ok(1),
                },
            ])));
            let (context, report) = operations
                .poll(&config, &adapter, "Write state")
                .await
                .unwrap();
            assert_eq!(context.operation_id, OperationId::new(0));
            assert_eq!(context.generation, generation);
            assert_eq!(report.outcome, PollOutcome::RetryLimitReached);
            assert_eq!(report.attempts.len(), 2);
            assert!(
                matches!(rx.try_recv().unwrap().data, UpdateData::OperationStarted(started) if started.context == context)
            );
            assert!(rx.try_recv().is_err());
        }
    }

    #[tokio::test]
    async fn closed_report_channel_prevents_starting_an_operation() {
        let (tx, rx) = mpsc::channel::<ScenarioUpdate>(1);
        drop(rx);
        let mut operations = Operations::new(
            TaskId(5),
            Generation::first(),
            SpecRevision::new(1),
            ChannelSender::for_test(tx),
        );
        let adapter = Scripted(Mutex::new(VecDeque::new()));
        let config = AttemptConfig::try_new(Duration::from_secs(1), 0, Duration::ZERO).unwrap();
        assert!(
            operations
                .poll(&config, &adapter, "Read state")
                .await
                .is_none()
        );
    }
}
