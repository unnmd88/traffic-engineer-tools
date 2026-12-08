//! Сценарий «повторяющийся SNMP GET»: с заданным темпом опрашивает устройство
//! GET-запросами и возвращает распарсенные значения.
//!
//! При сборке создаётся SNMP-соединение и резолвятся OID (по профилю, если он
//! задан). Затем по расписанию выполняются GET-запросы; каждый результат —
//! список `SnmpGetSample` (имя, OID, сырое и бизнес-значение).

use std::panic::AssertUnwindSafe;

use async_trait::async_trait;
use futures_util::FutureExt;
use tokio::{sync::watch, time::Instant};

use crate::{
    polling::{AttemptError, Pollable},
    snmp::{PreparedGet, SnmpError, SnmpGetSample, SnmpRequestOptions, prepare_get},
};

use crate::monitor::scenario::{
    PanicStage, ScenarioExecution, ScenarioExit, ScenarioOutcome, SnmpGetScenarioSpec, prepare,
    runtime::{
        Operations, RunBudget, RunMode, ScenarioContext, ScenarioUpdate, UpdateData,
        classify_error, fatal_request_error, panic_message, transport_timeout,
        wait_for_next_operation,
    },
    schedule::PollTimer,
};
use crate::monitor::{OperationReport, channel::ChannelSender};

pub(in crate::monitor::scenario) async fn run<M: From<ScenarioUpdate> + Send>(
    spec: SnmpGetScenarioSpec,
    context: ScenarioContext,
    mut budget: RunBudget,
    reports: &ChannelSender<M>,
    mut mode_rx: watch::Receiver<RunMode>,
) -> ScenarioExit {
    let ScenarioContext {
        task_id,
        generation,
        revision,
    } = context;
    let SnmpGetScenarioSpec {
        request,
        address,
        plan,
        schedule,
        attempt,
    } = spec;
    let options = SnmpRequestOptions {
        timeout: transport_timeout(&attempt),
    };
    let preparation = prepare_get(address, request.community, plan, options);
    let request = match prepare::run(context, &attempt, preparation).await {
        Ok(request) => GetOperation(request),
        Err(error) => return ScenarioExit::build_failed(error),
    };

    let mut timer = PollTimer::new(schedule, Instant::now());
    if reports.send(context.update(UpdateData::Built)).is_err() {
        return ScenarioExit::Cancelled;
    }

    let mut operations = Operations::new(task_id, generation, revision, reports.clone());
    while wait_for_next_operation(&mut timer, &mut mode_rx, reports, context).await {
        let polling = operations.poll(&attempt, &request, "Read configured SNMP OIDs");
        let executed = AssertUnwindSafe(polling).catch_unwind().await;
        match executed {
            Ok(None) => return ScenarioExit::Cancelled,
            Ok(Some((operation, report))) => {
                let error = fatal_request_error(&report);
                let execution = ScenarioExecution::new(
                    operation,
                    OperationReport::from_poll(report, ScenarioOutcome::SnmpGet),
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

struct GetOperation(PreparedGet);

#[async_trait]
impl Pollable for GetOperation {
    type Error = SnmpError;
    type Output = Vec<SnmpGetSample>;

    async fn poll(&self) -> Result<Self::Output, AttemptError<Self::Error>> {
        self.0.execute().await.map_err(classify_error)
    }
}
