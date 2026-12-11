use chrono::Utc;
use tokio::{
    sync::{oneshot, watch},
    task::AbortHandle,
    time::Instant,
};

use super::super::{
    command::Command,
    restart_policy::{EXECUTION_FAILURE_LIMIT, EXECUTION_RECOVERY_RUNS, EXECUTION_RESTART_DELAY},
};
use crate::monitor::{
    EventData, Generation, MonitorCommandError, OperationFinished, RestartPlan, RestartPolicy,
    RunLimit, ScenarioExecution, ScenarioFailure, ScheduledScenario, SpecRevision, TaskCommandKind,
    TaskConfig, TaskDescription, TaskId, TaskSnapshot, TaskStatus, TaskTransition,
    TaskTransitionCause,
    scenario::{RunBudget, RunMode, ScenarioContext, ScenarioExit, UpdateData},
    task::Task,
};

pub(super) struct Entry {
    task: Task,
    state: State,
    generation: Option<Generation>,
    preparation_failures: u32,
    execution_failures: u32,
    completed_runs_at_launch: u64,
    last_failure: Option<ScenarioFailure>,
    last_transition: Option<TaskTransition>,
}

enum State {
    Idle,
    Live { phase: LivePhase, run: Box<LiveRun> },
    Restarting(AbortHandle),
    PausedWithoutWorker,
    // Preserve the applied phase while handling the exit and replaying deferred commands.
    Exiting(LivePhase),
    Stopped,
    Completed,
    Failed,
}

#[derive(Clone, Copy)]
enum LivePhase {
    Preparing,
    Active,
    Paused,
}

impl LivePhase {
    fn status(self) -> TaskStatus {
        match self {
            Self::Preparing => TaskStatus::Preparing,
            Self::Active => TaskStatus::Active,
            Self::Paused => TaskStatus::Paused,
        }
    }
}

impl State {
    fn status(&self) -> TaskStatus {
        match self {
            Self::Idle => TaskStatus::Idle,
            Self::Live { phase, .. } | Self::Exiting(phase) => phase.status(),
            Self::Restarting(_) => TaskStatus::Restarting,
            Self::PausedWithoutWorker => TaskStatus::Paused,
            Self::Stopped => TaskStatus::Stopped,
            Self::Completed => TaskStatus::Completed,
            Self::Failed => TaskStatus::Failed,
        }
    }

    fn can_start(&self) -> bool {
        matches!(self, Self::Idle | Self::Stopped | Self::Completed | Self::Failed)
    }
}

pub(super) struct Launch {
    pub context: ScenarioContext,
    pub scenario: ScheduledScenario,
    pub budget: RunBudget,
}

pub(super) struct WorkerExit {
    pub operation_finished: Option<EventData>,
    pub transition: Option<EventData>,
    pub pending: Vec<Command>,
}

impl Entry {
    pub fn new(id: TaskId, config: TaskConfig) -> Self {
        Self {
            task: Task::new(id, config),
            state: State::Idle,
            generation: None,
            preparation_failures: 0,
            execution_failures: 0,
            completed_runs_at_launch: 0,
            last_failure: None,
            last_transition: None,
        }
    }

    pub fn generation(&self) -> Generation {
        self.generation.unwrap_or(Generation::first())
    }

    pub fn revision(&self) -> SpecRevision {
        self.task.revision()
    }

    pub fn has_live_worker(&self) -> bool {
        matches!(self.state, State::Live { .. })
    }

    pub fn snapshot(&self) -> TaskSnapshot {
        self.task.snapshot(
            self.state.status(),
            self.last_transition.as_ref(),
            self.last_failure.as_ref(),
        )
    }

    pub fn description(&self) -> TaskDescription {
        TaskDescription::from(self.task.config())
    }

    pub fn update_config(&mut self, config: TaskConfig) -> Result<EventData, MonitorCommandError> {
        if !self.state.can_start() {
            return Err(MonitorCommandError::TaskUpdateWhileRunning {
                task_id: self.task.id(),
                status: self.state.status(),
            });
        }
        self.task.update_config(config);
        Ok(EventData::TaskConfigurationChanged(Box::new(self.description())))
    }

    pub fn start(
        &mut self,
        limit: RunLimit,
        cause: TaskTransitionCause,
        spawn: impl FnOnce(Launch) -> LiveRun,
    ) -> Result<Option<EventData>, MonitorCommandError> {
        if !self.state.can_start() {
            return if self.task.run_limit() == Some(limit) {
                Ok(None)
            } else {
                Err(MonitorCommandError::TaskAlreadyRunning(self.task.id()))
            };
        }
        self.task.begin_run(limit);
        self.last_failure = None;
        self.preparation_failures = 0;
        self.execution_failures = 0;
        Ok(self.launch(cause, spawn))
    }

    fn launch(
        &mut self,
        cause: TaskTransitionCause,
        spawn: impl FnOnce(Launch) -> LiveRun,
    ) -> Option<EventData> {
        let generation = self
            .generation
            .map_or(Generation::first(), Generation::next);
        self.completed_runs_at_launch = self.task.completed_runs();
        let launch = Launch {
            context: ScenarioContext {
                task_id: self.task.id(),
                generation,
                revision: self.task.revision(),
            },
            scenario: self.task.config().scenario().clone(),
            budget: RunBudget::new(
                self.task.run_limit().expect("started task"),
                self.completed_runs_at_launch,
            ),
        };
        let run = spawn(launch);
        self.generation = Some(generation);
        self.transition(
            State::Live {
                phase: LivePhase::Preparing,
                run: Box::new(run),
            },
            cause,
            None,
        )
    }

    pub fn request_mode(
        &mut self,
        mode: RunMode,
        spawn: impl FnOnce(Launch) -> LiveRun,
    ) -> Option<EventData> {
        match &self.state {
            State::Live { run, .. } => {
                run.mode.send_if_modified(|current| {
                    let changed = *current != mode;
                    *current = mode;
                    changed
                });
                None
            }
            State::Restarting(_) | State::Exiting(_) if mode == RunMode::Paused => self.transition(
                State::PausedWithoutWorker,
                TaskTransitionCause::Command(TaskCommandKind::Pause),
                None,
            ),
            State::PausedWithoutWorker | State::Exiting(LivePhase::Paused)
                if mode == RunMode::Running =>
            {
                self.preparation_failures = 0;
                self.launch(TaskTransitionCause::Command(TaskCommandKind::Resume), spawn)
            }
            _ => None,
        }
    }

    pub fn restart_due(
        &mut self,
        generation: Generation,
        attempt: u32,
        spawn: impl FnOnce(Launch) -> LiveRun,
    ) -> Option<EventData> {
        if self.generation != Some(generation) || !matches!(self.state, State::Restarting(_)) {
            return None;
        }
        self.launch(TaskTransitionCause::RestartDue { attempt }, spawn)
    }

    pub fn defer_command(&mut self, command: Command) -> Option<Command> {
        let State::Live { run, .. } = &mut self.state else {
            return Some(command);
        };
        if matches!(command, Command::StopTask { .. } | Command::RemoveTask { .. }) {
            run.cancel();
        }
        match &mut run.control {
            RunControl::Open(_) => Some(command),
            RunControl::Closing(pending) => {
                pending.push(command);
                None
            }
        }
    }

    pub fn stop(&mut self, cause: TaskTransitionCause) -> Option<EventData> {
        if let State::Live { run, .. } = &mut self.state {
            run.cancel();
            return None;
        }
        if self.state.can_start() {
            return None;
        }
        self.preparation_failures = 0;
        self.transition(State::Stopped, cause, None)
    }

    pub fn remove(self) {
        if let State::Restarting(timer) = self.state {
            timer.abort();
        }
    }

    pub fn update(&mut self, generation: Generation, update: UpdateData) -> Option<EventData> {
        if self.generation != Some(generation) {
            return None;
        }
        let State::Live { phase, .. } = &mut self.state else {
            return None;
        };
        let previous = phase.status();
        let (next, cause) = match update {
            UpdateData::Built => {
                self.preparation_failures = 0;
                self.last_failure = None;
                (LivePhase::Active, TaskTransitionCause::ScenarioReady)
            }
            UpdateData::OperationStarted(operation) => {
                return Some(EventData::OperationStarted(operation));
            }
            UpdateData::RunFinished(execution) => return Some(self.record(execution, true)),
            UpdateData::Paused => {
                (LivePhase::Paused, TaskTransitionCause::Command(TaskCommandKind::Pause))
            }
            UpdateData::Resumed => {
                (LivePhase::Active, TaskTransitionCause::Command(TaskCommandKind::Resume))
            }
        };
        *phase = next;
        self.record_transition(previous, cause, None)
    }

    pub fn exited(
        &mut self,
        generation: Generation,
        outcome: ScenarioExit,
        restart: &RestartPolicy,
        schedule: impl FnOnce(Instant, u32) -> AbortHandle,
    ) -> Option<WorkerExit> {
        if self.generation != Some(generation) {
            return None;
        }
        let State::Live { phase, .. } = self.state else {
            return None;
        };
        let State::Live { run, .. } = std::mem::replace(&mut self.state, State::Exiting(phase))
        else {
            unreachable!();
        };
        let desired = *run.mode.borrow();
        let closing = matches!(run.control, RunControl::Closing(_));
        let mut exit = WorkerExit {
            operation_finished: None,
            transition: None,
            pending: match run.control {
                RunControl::Open(_) => Vec::new(),
                RunControl::Closing(pending) => pending,
            },
        };
        let failure = match outcome {
            ScenarioExit::Completed(last_run) => {
                exit.operation_finished = last_run.map(|result| self.record(result, true));
                let cause = match self.task.run_limit() {
                    Some(RunLimit::Runs(limit)) if self.task.completed_runs() == limit.get() => {
                        TaskTransitionCause::LimitReached { limit: limit.get() }
                    }
                    _ => TaskTransitionCause::ScenarioCompleted,
                };
                exit.transition = self.transition(State::Completed, cause, None);
                return Some(exit);
            }
            ScenarioExit::PreparationFailed(error) => Some(ScenarioFailure::Preparation(*error)),
            ScenarioExit::ExecutionFailed(error, execution) => {
                exit.operation_finished = Some(self.record(execution, false));
                Some(ScenarioFailure::Execution(*error))
            }
            ScenarioExit::Panicked { stage, reason } => {
                Some(ScenarioFailure::Panicked { stage, reason })
            }
            ScenarioExit::Cancelled => None,
        };
        exit.transition = failure.and_then(|failure| {
            self.last_failure = Some(failure.clone());
            if closing {
                return None;
            }
            self.recover(failure, desired, restart, schedule)
        });
        Some(exit)
    }

    fn record(&mut self, execution: ScenarioExecution, counted: bool) -> EventData {
        let finished = OperationFinished::from_execution(&execution);
        if counted {
            self.task.apply_execution(execution);
            self.task.record_completed_run();
            self.last_failure = None;
            let runs_in_generation = self.task.completed_runs() - self.completed_runs_at_launch;
            if runs_in_generation >= EXECUTION_RECOVERY_RUNS {
                self.execution_failures = 0;
            }
        } else {
            self.task.store_execution(execution);
        }
        EventData::OperationFinished(finished)
    }

    fn recover(
        &mut self,
        failure: ScenarioFailure,
        desired: RunMode,
        restart: &RestartPolicy,
        schedule: impl FnOnce(Instant, u32) -> AbortHandle,
    ) -> Option<EventData> {
        let cause = TaskTransitionCause::Failure(Box::new(failure));
        let (attempt, delay) = if matches!(self.state, State::Exiting(LivePhase::Preparing)) {
            self.preparation_failures = self.preparation_failures.saturating_add(1);
            let attempt = self.preparation_failures;
            (attempt, restart.delay(attempt))
        } else {
            self.execution_failures += 1;
            let attempt = self.execution_failures;
            if attempt >= EXECUTION_FAILURE_LIMIT {
                return self.transition(State::Failed, cause, None);
            }
            (attempt, EXECUTION_RESTART_DELAY)
        };
        if desired == RunMode::Paused {
            return self.transition(State::PausedWithoutWorker, cause, None);
        }
        let deadline = Instant::now() + delay;
        let plan = RestartPlan {
            attempt,
            scheduled_at: Utc::now() + delay,
        };
        let timer = schedule(deadline, attempt);
        self.transition(State::Restarting(timer), cause, Some(plan))
    }

    fn transition(
        &mut self,
        next: State,
        cause: TaskTransitionCause,
        restart: Option<RestartPlan>,
    ) -> Option<EventData> {
        let previous = self.state.status();
        if let State::Restarting(timer) = std::mem::replace(&mut self.state, next) {
            timer.abort();
        }
        self.record_transition(previous, cause, restart)
    }

    fn record_transition(
        &mut self,
        previous: TaskStatus,
        cause: TaskTransitionCause,
        restart: Option<RestartPlan>,
    ) -> Option<EventData> {
        let current = self.state.status();
        if previous == current {
            return None;
        }
        let run_limit = match cause {
            TaskTransitionCause::InitialStart
            | TaskTransitionCause::Command(TaskCommandKind::Start) => self.task.run_limit(),
            _ => None,
        };
        let transition = TaskTransition {
            previous,
            current,
            cause,
            restart,
            run_limit,
            at: Utc::now(),
        };
        self.last_transition = Some(transition.clone());
        Some(EventData::TaskStateChanged(Box::new(transition)))
    }
}

pub(super) struct LiveRun {
    mode: watch::Sender<RunMode>,
    control: RunControl,
}

enum RunControl {
    Open(oneshot::Sender<()>),
    Closing(Vec<Command>),
}

impl LiveRun {
    pub fn new(mode: watch::Sender<RunMode>, cancel: oneshot::Sender<()>) -> Self {
        Self {
            mode,
            control: RunControl::Open(cancel),
        }
    }

    fn cancel(&mut self) {
        if let RunControl::Open(_) = self.control {
            let RunControl::Open(cancel) =
                std::mem::replace(&mut self.control, RunControl::Closing(Vec::new()))
            else {
                unreachable!();
            };
            let _ = cancel.send(());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{future::pending, time::Duration};

    use super::*;
    use crate::{monitor::PollSchedule, polling::AttemptConfig, snmp::ScenarioSpec};

    #[tokio::test(start_paused = true)]
    async fn panic_before_built_uses_preparation_backoff() {
        let plan = ScenarioSpec::get("127.0.0.1", "public", ["1.3.6.1.2.1.1.0"])
            .plan()
            .unwrap();
        let scenario = ScheduledScenario::snmp(
            plan,
            PollSchedule::fixed_delay(Duration::from_secs(1)).unwrap(),
            AttemptConfig::try_new(Duration::from_secs(1), 0, Duration::ZERO).unwrap(),
        )
        .unwrap();
        let config = TaskConfig::try_new("test".to_owned(), scenario, 1).unwrap();
        let mut entry = Entry::new(TaskId(1), config);
        let (mode, _mode_rx) = watch::channel(RunMode::Running);
        let (cancel, _stop) = oneshot::channel();
        entry
            .start(RunLimit::Unlimited, TaskTransitionCause::InitialStart, |_| {
                LiveRun::new(mode, cancel)
            })
            .unwrap();
        entry.preparation_failures = 1;
        entry.execution_failures = 2;

        let started = Instant::now();
        let mut timers = tokio::task::JoinSet::new();
        let exit = entry.exited(
            entry.generation(),
            ScenarioExit::Panicked {
                stage: crate::monitor::PanicStage::Runtime,
                reason: "preparation panic".to_owned(),
            },
            &RestartPolicy::default(),
            |deadline, attempt| {
                assert_eq!(deadline - started, Duration::from_secs(2));
                assert_eq!(attempt, 2);
                timers.spawn(pending::<()>())
            },
        );

        assert!(exit.is_some());
        assert_eq!(entry.preparation_failures, 2);
        assert_eq!(entry.execution_failures, 2);
        let transition = entry.snapshot().last_transition.unwrap();
        assert_eq!(transition.current, TaskStatus::Restarting);
        assert_eq!(transition.restart.unwrap().attempt, 2);
    }
}
