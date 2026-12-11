use std::{future::Future, panic::AssertUnwindSafe};

use futures_util::FutureExt;
use tokio::time::{Duration, Instant, timeout_at};
use tracing::Instrument;

use super::{
    ScenarioBuildError,
    runtime::{ScenarioContext, panic_message},
};

pub(super) async fn run<T>(
    context: ScenarioContext,
    timeout: Duration,
    preparation: impl Future<Output = Result<T, ScenarioBuildError>>,
) -> Result<T, ScenarioBuildError> {
    let started = Instant::now();
    let span = tracing::info_span!(
        "scenario_preparation",
        task_id = %context.task_id,
        generation = ?context.generation,
    );
    let executed = AssertUnwindSafe(timeout_at(started + timeout, preparation).instrument(span))
        .catch_unwind()
        .await;
    let result = match executed {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => Err(ScenarioBuildError::Timeout),
        Err(panic) => Err(ScenarioBuildError::Panicked(panic_message(panic.as_ref()))),
    };
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    match &result {
        Ok(_) => tracing::info!(
            task_id = %context.task_id,
            generation = ?context.generation,
            elapsed_ms,
            "scenario preparation finished"
        ),
        Err(error) => tracing::warn!(
            task_id = %context.task_id,
            generation = ?context.generation,
            elapsed_ms,
            %error,
            "scenario preparation failed"
        ),
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::{Generation, SpecRevision, TaskId};

    #[tokio::test(start_paused = true)]
    async fn deadline_and_panic_preserve_typed_failures() {
        let context = ScenarioContext {
            task_id: TaskId(7),
            generation: Generation::first(),
            revision: SpecRevision::new(1),
        };
        let timeout = Duration::from_millis(10);

        let timed_out =
            run(context, timeout, std::future::pending::<Result<(), ScenarioBuildError>>());
        assert_eq!(timed_out.await, Err(ScenarioBuildError::Timeout));

        let panicked = run::<()>(context, timeout, async {
            panic!("preparation test panic");
        })
        .await;
        assert_eq!(panicked, Err(ScenarioBuildError::Panicked("preparation test panic".into())));
    }
}
