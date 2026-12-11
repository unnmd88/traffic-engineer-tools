//! Schedules a prepared SNMP GET or SET.

use std::panic::AssertUnwindSafe;

use async_trait::async_trait;
use futures_util::FutureExt;
use tokio::{
    sync::watch,
    time::{Duration, Instant},
};

use crate::{
    polling::{AttemptConfig, AttemptError, PollDetails, PollReport, Pollable},
    snmp::{PreparedGet, PreparedSet, ScenarioError, SnmpError, SnmpGetSample, SnmpRequestOptions},
};

use crate::monitor::scenario::{
    PanicStage, PollSchedule, ScenarioBuildError, ScenarioExecution, ScenarioExecutionError,
    ScenarioExit, ScenarioOutcome, prepare,
    runtime::{
        Operations, RunBudget, RunMode, ScenarioContext, ScenarioUpdate, UpdateData, panic_message,
        wait_for_next_operation,
    },
    schedule::PollTimer,
    spec::SnmpPoll,
};
use crate::monitor::{OperationReport, channel::ChannelSender};

pub(in crate::monitor::scenario) async fn run<M: From<ScenarioUpdate> + Send>(
    poll: SnmpPoll,
    context: ScenarioContext,
    budget: RunBudget,
    reports: &ChannelSender<M>,
    mode_rx: watch::Receiver<RunMode>,
) -> ScenarioExit {
    let SnmpPoll {
        plan,
        schedule,
        attempt,
    } = poll;
    let transport_timeout = attempt.timeout().saturating_add(Duration::from_secs(1));
    let preparation_timeout = transport_timeout.saturating_mul(2);
    let options = SnmpRequestOptions {
        timeout: transport_timeout,
    };
    let preparation = async {
        plan.prepare(options).await.map_err(|error| match error {
            ScenarioError::Input(error) => SnmpError::from(error).into(),
            ScenarioError::Snmp(error) => error.into(),
            error => ScenarioBuildError::Other(error.to_string()),
        })
    };
    let prepared = match prepare::run(context, preparation_timeout, preparation).await {
        Ok(prepared) => prepared,
        Err(error) => return ScenarioExit::build_failed(error),
    };
    let run = ScheduledRun {
        schedule,
        attempt,
        context,
        budget,
        reports,
        mode_rx,
    };
    if let Some(request) = prepared.as_get() {
        run.execute(request, "Read configured SNMP OIDs", ScenarioOutcome::SnmpGet)
            .await
    } else {
        let request = prepared
            .as_set()
            .expect("only GET and SET plans can be scheduled");
        run.execute(request, "Write configured SNMP values", ScenarioOutcome::SnmpSet)
            .await
    }
}

struct ScheduledRun<'a, M> {
    schedule: PollSchedule,
    attempt: AttemptConfig,
    context: ScenarioContext,
    budget: RunBudget,
    reports: &'a ChannelSender<M>,
    mode_rx: watch::Receiver<RunMode>,
}

impl<M: From<ScenarioUpdate> + Send> ScheduledRun<'_, M> {
    async fn execute<P: Pollable<Error = SnmpError>>(
        self,
        request: &P,
        purpose: &str,
        outcome: fn(PollDetails<P::Output, SnmpError>) -> ScenarioOutcome,
    ) -> ScenarioExit {
        let Self {
            schedule,
            attempt,
            context,
            mut budget,
            reports,
            mut mode_rx,
        } = self;
        let ScenarioContext {
            task_id,
            generation,
            revision,
        } = context;
        let mut timer = PollTimer::new(schedule, Instant::now());
        if reports.send(context.update(UpdateData::Built)).is_err() {
            return ScenarioExit::Cancelled;
        }

        let mut operations = Operations::new(task_id, generation, revision, reports.clone());
        while wait_for_next_operation(&mut timer, &mut mode_rx, reports, context).await {
            let polling = operations.poll(&attempt, request, purpose);
            let executed = AssertUnwindSafe(polling).catch_unwind().await;
            match executed {
                Ok(None) => return ScenarioExit::Cancelled,
                Ok(Some((operation, report))) => {
                    let error = fatal_request_error(&report);
                    let execution = ScenarioExecution::new(
                        operation,
                        OperationReport::from_poll(report, outcome),
                    );
                    if let Some(error) = error {
                        return ScenarioExit::ExecutionFailed(Box::new(error), execution);
                    }
                    timer.execution_finished(Instant::now());
                    if budget.record_finished_run() {
                        return ScenarioExit::Completed(Some(execution));
                    }
                    if reports
                        .send(context.update(UpdateData::RunFinished(execution)))
                        .is_err()
                    {
                        return ScenarioExit::Cancelled;
                    }
                }
                Err(panic) => {
                    return ScenarioExit::panicked(
                        PanicStage::Execution,
                        panic_message(panic.as_ref()),
                    );
                }
            }
        }
        ScenarioExit::Cancelled
    }
}

fn classify_error(error: SnmpError) -> AttemptError<SnmpError> {
    match error {
        SnmpError::Network { .. } | SnmpError::Timeout { .. } => AttemptError::Retryable(error),
        _ => AttemptError::NonRetryable(error),
    }
}

/// An error response from the device is a negative result of the request.
fn fatal_request_error<T>(report: &PollReport<T, SnmpError>) -> Option<ScenarioExecutionError> {
    report
        .non_retryable_error()
        .filter(|error| !matches!(error, SnmpError::Protocol { .. }))
        .cloned()
        .map(ScenarioExecutionError::from)
}

#[async_trait]
impl Pollable for PreparedGet {
    type Error = SnmpError;
    type Output = Vec<SnmpGetSample>;

    async fn poll(&self) -> Result<Self::Output, AttemptError<Self::Error>> {
        self.execute().await.map_err(classify_error)
    }
}

#[async_trait]
impl Pollable for PreparedSet {
    type Error = SnmpError;
    type Output = ();

    async fn poll(&self) -> Result<Self::Output, AttemptError<Self::Error>> {
        self.execute().await.map_err(classify_error)
    }
}
