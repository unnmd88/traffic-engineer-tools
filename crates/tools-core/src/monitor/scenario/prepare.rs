use std::{future::Future, panic::AssertUnwindSafe};

use async_trait::async_trait;
use chrono::Utc;
use futures_util::FutureExt;
use tokio::time::{Duration, Instant, timeout_at};
use tracing::Instrument;

use crate::{
    Scn,
    monitor::{TaskProgress, channel::ChannelSender, task::TaskId},
    polling::{
        AttemptConfig, AttemptError, AttemptOutcome, PollOutcome, PollProgress, PollReport,
        Pollable, poll_observed,
    },
    snmp::{
        PreparedGet, PreparedSet, SnmpClient, SnmpError, SnmpGetSpec, SnmpProfile,
        SnmpRequestOptions, SnmpSetSpec,
        prepare::{PreparationRunner, PreparationStep, prepare_get_with, prepare_set_with},
    },
};

use super::{
    Generation, ScenarioBuildError,
    runtime::{
        ScenarioUpdate, UpdateData, build_timeout, classify_error, panic_message, transport_timeout,
    },
};

struct Preparation<M> {
    task_id: TaskId,
    generation: Generation,
    reports: ChannelSender<M>,
    deadline: Instant,
    options: SnmpRequestOptions,
}

impl<M: From<ScenarioUpdate>> Preparation<M> {
    fn new(
        task_id: TaskId,
        generation: Generation,
        reports: ChannelSender<M>,
        attempt: AttemptConfig,
    ) -> Self {
        Self {
            task_id,
            generation,
            reports,
            deadline: Instant::now() + build_timeout(&attempt),
            options: SnmpRequestOptions {
                timeout: transport_timeout(&attempt),
            },
        }
    }

    fn progress(&self, message: &str) {
        let progress = TaskProgress {
            at: Utc::now(),
            message: message.to_string(),
        };
        tracing::info!(task_id = %self.task_id, generation = ?self.generation,
            at = %progress.at, message = %progress.message, "scenario preparation progress");
        let _ = self.reports.send(ScenarioUpdate {
            task_id: self.task_id,
            generation: self.generation,
            data: UpdateData::Progress(progress),
        });
    }

    async fn action<T>(
        &self,
        message: &str,
        execute: impl Future<Output = Result<T, ScenarioBuildError>>,
    ) -> Result<T, ScenarioBuildError> {
        self.progress(message);
        let started = Instant::now();
        let executed = AssertUnwindSafe(timeout_at(self.deadline, execute)
            .instrument(tracing::info_span!("preparation_action", task_id = %self.task_id, generation = ?self.generation, message)))
            .catch_unwind().await;
        let result = match executed {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(ScenarioBuildError::Timeout),
            Err(panic) => Err(ScenarioBuildError::Panicked(panic_message(panic.as_ref()))),
        };
        match &result {
            Ok(_) => {
                tracing::info!(task_id = %self.task_id, generation = ?self.generation, message,
                elapsed_ms = started.elapsed().as_secs_f64() * 1000.0, "preparation action finished")
            }
            Err(error) => {
                tracing::warn!(task_id = %self.task_id, generation = ?self.generation, message,
                %error, elapsed_ms = started.elapsed().as_secs_f64() * 1000.0, "preparation action failed")
            }
        }
        result
    }
}

impl<M: From<ScenarioUpdate> + Send> PreparationRunner for Preparation<M> {
    type Error = ScenarioBuildError;

    async fn run<T: Send>(
        &self,
        step: PreparationStep,
        execute: impl Future<Output = Result<T, SnmpError>> + Send,
    ) -> Result<T, Self::Error> {
        self.action(step_message(step), async { execute.await.map_err(Self::Error::from) })
            .await
    }

    async fn read_scn(
        &self,
        profile: SnmpProfile,
        client: &SnmpClient,
    ) -> Result<Scn, Self::Error> {
        let settings = AttemptConfig::try_new(self.options.timeout, 0, Duration::ZERO)
            .expect("transport timeout is positive");
        self.action(step_message(PreparationStep::DiscoverScn), async {
            let request = ScnRequest { client, profile };
            let report = poll_observed(&settings, &request, log_attempt).await;
            scn_result(report)
        })
        .await
    }
}

fn step_message(step: PreparationStep) -> &'static str {
    match step {
        PreparationStep::ReadClient => "Creating SNMP read client",
        PreparationStep::WriteClient => "Creating SNMP write client",
        PreparationStep::DiscoverScn => "Reading SCN: selected OIDs require a site identifier",
        PreparationStep::ResolveOids => "Resolving OIDs",
    }
}

fn log_attempt(progress: PollProgress<'_, SnmpError>) {
    match progress {
        PollProgress::Started { .. } => {}
        PollProgress::AttemptStarted {
            number,
            started_after,
        } => tracing::info!(
            attempt = number,
            started_after_ms = started_after.as_secs_f64() * 1000.0,
            "SCN request attempt started"
        ),
        PollProgress::AttemptFinished { number, report } => match &report.outcome {
            AttemptOutcome::Succeeded => tracing::info!(
                attempt = number,
                elapsed_ms = report.elapsed.as_secs_f64() * 1000.0,
                "SCN request attempt succeeded"
            ),
            outcome => tracing::warn!(
                attempt = number,
                ?outcome,
                elapsed_ms = report.elapsed.as_secs_f64() * 1000.0,
                "SCN request attempt failed"
            ),
        },
    }
}

struct ScnRequest<'a> {
    client: &'a SnmpClient,
    profile: SnmpProfile,
}

#[async_trait]
impl Pollable for ScnRequest<'_> {
    type Output = Scn;
    type Error = SnmpError;

    async fn poll(&self) -> Result<Self::Output, AttemptError<Self::Error>> {
        self.profile
            .discover_scn(self.client)
            .await
            .map_err(classify_error)
    }
}

fn scn_result(report: PollReport<Scn, SnmpError>) -> Result<Scn, ScenarioBuildError> {
    match report.outcome {
        PollOutcome::Succeeded(scn) => Ok(scn),
        PollOutcome::RetryLimitReached | PollOutcome::NonRetryableFailure => {
            let error = match report.attempts.last().map(|attempt| &attempt.outcome) {
                Some(AttemptOutcome::Failed { error, .. }) => {
                    ScenarioBuildError::Snmp(error.clone())
                }
                _ => ScenarioBuildError::Timeout,
            };
            Err(error)
        }
    }
}

pub(super) async fn get<M: From<ScenarioUpdate> + Send>(
    spec: SnmpGetSpec,
    attempt: AttemptConfig,
    task_id: TaskId,
    generation: Generation,
    reports: ChannelSender<M>,
) -> Result<PreparedGet, ScenarioBuildError> {
    let preparation = Preparation::new(task_id, generation, reports, attempt);
    prepare_get_with(spec, preparation.options, &preparation).await
}

pub(super) async fn set<M: From<ScenarioUpdate> + Send>(
    spec: SnmpSetSpec,
    attempt: AttemptConfig,
    task_id: TaskId,
    generation: Generation,
    reports: ChannelSender<M>,
) -> Result<PreparedSet, ScenarioBuildError> {
    let preparation = Preparation::new(task_id, generation, reports, attempt);
    prepare_set_with(spec, preparation.options, &preparation).await
}

#[cfg(test)]
mod tests {
    use tokio::sync::mpsc;

    use super::*;

    fn settings() -> AttemptConfig {
        AttemptConfig::try_new(Duration::from_millis(10), 0, Duration::ZERO).unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn activity_is_reported_before_the_action_completes() {
        let (tx, mut rx) = mpsc::unbounded_channel::<ScenarioUpdate>();
        let preparation = Preparation::new(
            TaskId(7),
            Generation::first(),
            ChannelSender::for_test(tx),
            settings(),
        );
        let (release, wait) = tokio::sync::oneshot::channel::<()>();
        let mut action = Box::pin(preparation.action("Waiting for configuration", async {
            wait.await.unwrap();
            Ok(())
        }));
        assert!(futures_util::poll!(action.as_mut()).is_pending());
        let ScenarioUpdate {
            task_id,
            generation,
            data,
        } = rx.try_recv().unwrap();
        let UpdateData::Progress(progress) = data else {
            panic!("expected preparation activity");
        };
        assert_eq!(task_id, TaskId(7));
        assert_eq!(generation, Generation::first());
        assert_eq!(progress.message, "Waiting for configuration");
        release.send(()).unwrap();
        action.await.unwrap();
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn deadline_and_panic_preserve_typed_failures() {
        for panics in [false, true] {
            let (tx, mut rx) = mpsc::unbounded_channel::<ScenarioUpdate>();
            let preparation = Preparation::new(
                TaskId(7),
                Generation::first(),
                ChannelSender::for_test(tx),
                settings(),
            );
            let result = preparation
                .action("Preparing resources", async {
                    assert!(!panics, "preparation test panic");
                    std::future::pending::<()>().await;
                    Ok(())
                })
                .await;
            if panics {
                assert!(
                    matches!(result, Err(ScenarioBuildError::Panicked(reason)) if reason == "preparation test panic")
                );
            } else {
                assert_eq!(result, Err(ScenarioBuildError::Timeout));
            }
            assert!(matches!(rx.try_recv().unwrap().data, UpdateData::Progress(_)));
            assert!(rx.try_recv().is_err());
        }
    }
}
