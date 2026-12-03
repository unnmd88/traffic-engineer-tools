use chrono::Utc;
use tokio::{
    sync::{broadcast, mpsc, oneshot, watch},
    task::JoinSet,
    time::{Instant, sleep_until},
};
use tracing::Instrument;

use super::{
    super::{
        command::Command,
        event_output::log_event,
        restart_policy::{
            EXECUTION_FAILURE_LIMIT, EXECUTION_RECOVERY_RUNS, EXECUTION_RESTART_DELAY,
        },
    },
    entry::{Entry, Execution, LiveRun},
    queue_pressure::QueuePressure,
    task_registry::TaskRegistry,
};
use crate::monitor::{
    EventData, EventMeta, Generation, MonitorCommandError, MonitorEvent, MonitorHandle, MonitorId,
    MonitorSnapshot, MonitorSubscription, OperationFinished, RestartPlan, RestartPolicy, RunLimit,
    ScenarioExecution, ScenarioFailure, TaskCommandKind, TaskConfig, TaskDescription, TaskId,
    TaskStatus, TaskTransitionCause,
    channel::ChannelSender,
    scenario::{
        RunBudget, RunMode, ScenarioChannels, ScenarioContext, ScenarioExit, ScenarioUpdate,
        UpdateData, execute,
    },
};

pub(super) enum Message {
    Command(Box<Command>),
    Update(ScenarioUpdate),
    Exited(ScenarioContext, ScenarioExit),
}

pub(in crate::monitor::runtime) struct QueuedMessage {
    message: Message,
    enqueued_at: Instant,
}

impl From<Message> for QueuedMessage {
    fn from(message: Message) -> Self {
        Self {
            message,
            enqueued_at: Instant::now(),
        }
    }
}

impl From<Command> for QueuedMessage {
    fn from(command: Command) -> Self {
        Message::Command(Box::new(command)).into()
    }
}

impl From<ScenarioUpdate> for QueuedMessage {
    fn from(update: ScenarioUpdate) -> Self {
        Message::Update(update).into()
    }
}

pub(in crate::monitor::runtime) struct Orchestrator {
    id: MonitorId,
    seq: u64,
    tasks: TaskRegistry,
    initial: Vec<(TaskId, RunLimit)>,
    tx: ChannelSender<QueuedMessage>,
    rx: mpsc::UnboundedReceiver<QueuedMessage>,
    queue_pressure: QueuePressure,
    events: broadcast::Sender<MonitorEvent>,
    workers: JoinSet<()>,
    restart: RestartPolicy,
    stopping: bool,
    shutdown: Option<oneshot::Sender<()>>,
}

impl Orchestrator {
    pub(in crate::monitor::runtime) fn new(
        id: MonitorId,
        tasks: TaskRegistry,
        initial: Vec<(TaskId, RunLimit)>,
        events: broadcast::Sender<MonitorEvent>,
        ordered_queue_capacity: usize,
    ) -> (Self, MonitorHandle) {
        let (tx, rx) = mpsc::unbounded_channel();
        let tx = ChannelSender::monitored(tx, id, ordered_queue_capacity);
        let handle = MonitorHandle::new(id, tx.clone(), events.downgrade());
        let actor = Self {
            id,
            seq: 0,
            tasks,
            initial,
            tx,
            rx,
            queue_pressure: QueuePressure::default(),
            events,
            workers: JoinSet::new(),
            restart: RestartPolicy::default(),
            stopping: false,
            shutdown: None,
        };
        (actor, handle)
    }

    fn snapshot(&self) -> MonitorSnapshot {
        self.tasks.snapshot(self.id, self.seq)
    }

    #[tracing::instrument(name = "monitor", skip_all, fields(monitor_id = %self.id))]
    pub(in crate::monitor::runtime) async fn run(mut self) {
        let initial = std::mem::take(&mut self.initial);
        for &(id, _) in &initial {
            self.registered(id);
        }
        for (id, limit) in initial {
            self.start(id, limit, TaskTransitionCause::InitialStart)
                .expect("registered initial task");
        }
        loop {
            if self.stopping
                && self
                    .tasks
                    .entries
                    .values()
                    .all(|entry| !matches!(entry.execution, Execution::Live(_)))
            {
                break;
            }
            tokio::select! {
                Some(message) = self.rx.recv() => self.handle_message(message),
                Some(joined) = self.workers.join_next() => {
                    if let Err(error) = joined && error.is_panic() {
                        std::panic::resume_unwind(error.into_panic());
                    }
                }
            }
        }
        drop(self.rx);
        self.workers.shutdown().await;
        if let Some(reply) = self.shutdown {
            let _ = reply.send(());
        }
    }

    fn handle_message(&mut self, queued: QueuedMessage) {
        self.tx.message_received();
        self.queue_pressure
            .report(self.id, self.rx.len() + 1, queued.enqueued_at);
        match queued.message {
            Message::Command(command) if !self.stopping => self.command(*command),
            Message::Command(_) => {}
            Message::Update(update) => self.update_from_scenario(update),
            Message::Exited(context, exit) => self.exited(context, exit),
        }
    }

    fn publish(&mut self, id: TaskId, data: EventData) {
        let entry = &self.tasks.entries[&id];
        let metadata = EventMeta {
            monitor_id: self.id,
            task_id: id,
            seq: self.seq,
            at: Utc::now(),
            generation: entry.generation.unwrap_or(Generation::first()),
            revision: entry.task.revision(),
        };
        self.seq += 1;
        let event = MonitorEvent { metadata, data };
        log_event(&event);
        let _ = self.events.send(event);
    }

    fn registered(&mut self, id: TaskId) {
        let description = TaskDescription::from(self.tasks.entries[&id].task.config());
        self.publish(id, EventData::TaskRegistered(Box::new(description)));
    }

    fn transition(
        &mut self,
        id: TaskId,
        status: TaskStatus,
        cause: TaskTransitionCause,
        plan: Option<RestartPlan>,
    ) {
        if let Some(event) = self
            .tasks
            .entries
            .get_mut(&id)
            .expect("registered task")
            .transition(status, cause, plan)
        {
            self.publish(id, event);
        }
    }

    fn entry(&mut self, id: TaskId) -> Result<&mut Entry, MonitorCommandError> {
        self.tasks
            .entries
            .get_mut(&id)
            .ok_or(MonitorCommandError::TaskNotFound(id))
    }

    fn command(&mut self, command: Command) {
        if let Some(id) = task_id(&command)
            && let Some(entry) = self.tasks.entries.get_mut(&id)
            && let Execution::Live(run) = &mut entry.execution
            && (run.is_closing()
                || matches!(command, Command::StopTask { .. } | Command::RemoveTask { .. }))
        {
            run.cancel();
            run.pending.push(command);
            return;
        }
        match command {
            Command::RegisterTask { config, reply } => {
                let _ = reply.send(self.register_task(config));
            }
            Command::AddAndStartTask {
                config,
                limit,
                reply,
            } => {
                let id = self.register_task(config);
                self.start(id, limit, TaskTransitionCause::Command(TaskCommandKind::Start))
                    .expect("newly registered task can start");
                let _ = reply.send(id);
            }
            Command::StartTask {
                task_id,
                limit,
                reply,
            } => {
                let _ = reply.send(self.start(
                    task_id,
                    limit,
                    TaskTransitionCause::Command(TaskCommandKind::Start),
                ));
            }
            Command::PauseTask { task_id, reply } => {
                let _ = reply.send(self.mode(task_id, RunMode::Paused));
            }
            Command::ResumeTask { task_id, reply } => {
                let _ = reply.send(self.mode(task_id, RunMode::Running));
            }
            Command::StopTask { task_id, reply } => {
                let _ = reply
                    .send(self.stop(task_id, TaskTransitionCause::Command(TaskCommandKind::Stop)));
            }
            Command::RemoveTask { task_id, reply } => {
                let result = if self.tasks.entries.contains_key(&task_id) {
                    self.publish(task_id, EventData::TaskRemoved);
                    self.tasks
                        .entries
                        .remove(&task_id)
                        .expect("registered task")
                        .cancel_timer();
                    Ok(())
                } else {
                    Err(MonitorCommandError::TaskNotFound(task_id))
                };
                let _ = reply.send(result);
            }
            Command::UpdateTask {
                task_id,
                spec,
                reply,
            } => {
                let result = self.update_config(task_id, spec);
                let _ = reply.send(result);
            }
            Command::GetSnapshot { reply } => {
                let _ = reply.send(self.snapshot());
            }
            Command::SubscribeWithSnapshot { reply } => {
                let _ = reply.send(MonitorSubscription {
                    events: self.events.subscribe(),
                    snapshot: self.snapshot(),
                });
            }
            Command::Respawn {
                task_id,
                generation,
                attempt,
            } => {
                if self.tasks.entries.get(&task_id).is_some_and(|entry| {
                    entry.generation == Some(generation)
                        && matches!(entry.execution, Execution::Backoff(_))
                }) {
                    self.launch(task_id, TaskTransitionCause::RestartDue { attempt });
                }
            }
            Command::Shutdown { reply } => {
                self.shutdown = Some(reply);
                self.begin_shutdown();
            }
        }
    }

    fn begin_shutdown(&mut self) {
        if self.stopping {
            return;
        }
        self.stopping = true;
        for id in self.tasks.entries.keys().copied().collect::<Vec<_>>() {
            self.stop_for_shutdown(id);
        }
    }

    fn stop_for_shutdown(&mut self, id: TaskId) {
        if let Some(entry) = self.tasks.entries.get_mut(&id) {
            if let Execution::Live(run) = &mut entry.execution {
                run.cancel();
            } else {
                self.stop(id, TaskTransitionCause::Shutdown)
                    .expect("registered task");
            }
        }
    }

    fn register_task(&mut self, config: TaskConfig) -> TaskId {
        let id = self.tasks.register(config);
        self.registered(id);
        id
    }

    fn update_config(&mut self, id: TaskId, spec: TaskConfig) -> Result<(), MonitorCommandError> {
        let entry = self.entry(id)?;
        if !entry.can_start() {
            return Err(MonitorCommandError::TaskUpdateWhileRunning {
                task_id: id,
                status: entry.status(),
            });
        }
        entry.task.update_config(spec);
        let description = TaskDescription::from(entry.task.config());
        self.publish(id, EventData::TaskConfigurationChanged(Box::new(description)));
        Ok(())
    }

    fn start(
        &mut self,
        id: TaskId,
        limit: RunLimit,
        cause: TaskTransitionCause,
    ) -> Result<(), MonitorCommandError> {
        let entry = self.entry(id)?;
        if !entry.can_start() {
            return if entry.task.run_limit() == Some(limit) {
                Ok(())
            } else {
                Err(MonitorCommandError::TaskAlreadyRunning(id))
            };
        }
        entry.task.begin_run(limit);
        entry.desired = RunMode::Running;
        entry.last_failure = None;
        entry.preparation_failures = 0;
        entry.execution_failures = 0;
        self.launch(id, cause);
        Ok(())
    }

    fn launch(&mut self, id: TaskId, cause: TaskTransitionCause) {
        let entry = self.tasks.entries.get_mut(&id).expect("registered task");
        let generation = entry
            .generation
            .map_or(Generation::first(), Generation::next);
        let context = ScenarioContext {
            task_id: id,
            generation,
            revision: entry.task.revision(),
        };
        entry.completed_runs_at_launch = entry.task.completed_runs();
        let budget = RunBudget::new(
            entry.task.run_limit().expect("started task"),
            entry.completed_runs_at_launch,
        );
        let (mode, rx) = watch::channel(entry.desired);
        let spec = entry.task.config().scenario().clone();
        let channels = ScenarioChannels {
            reports: self.tx.clone(),
            mode: rx,
        };
        entry.generation = Some(generation);
        entry.execution = Execution::Live(Box::new(LiveRun::spawn(
            &mut self.workers,
            self.tx.clone(),
            context,
            mode,
            move |cancel| {
                execute(spec, context, budget, channels, async move {
                    let _ = cancel.await;
                })
            },
        )));
        self.transition(id, TaskStatus::Preparing, cause, None);
    }

    fn mode(&mut self, id: TaskId, mode: RunMode) -> Result<(), MonitorCommandError> {
        let entry = self.entry(id)?;
        if entry.can_start() {
            return Ok(());
        }
        entry.desired = mode;
        if let Execution::Live(run) = &entry.execution {
            run.mode.send_if_modified(|current| {
                let changed = *current != mode;
                *current = mode;
                changed
            });
        } else if mode == RunMode::Paused {
            entry.cancel_timer();
            self.transition(
                id,
                TaskStatus::Paused,
                TaskTransitionCause::Command(TaskCommandKind::Pause),
                None,
            );
        } else if entry.status() == TaskStatus::Paused {
            entry.preparation_failures = 0;
            self.launch(id, TaskTransitionCause::Command(TaskCommandKind::Resume));
        }
        Ok(())
    }

    fn stop(&mut self, id: TaskId, cause: TaskTransitionCause) -> Result<(), MonitorCommandError> {
        let entry = self.entry(id)?;
        if !entry.can_start() {
            entry.cancel_timer();
            entry.preparation_failures = 0;
            self.transition(id, TaskStatus::Stopped, cause, None);
        }
        Ok(())
    }

    fn update_from_scenario(&mut self, update: ScenarioUpdate) {
        let id = update.task_id;
        let Some(entry) = self.tasks.entries.get_mut(&id) else {
            return;
        };
        if !entry.is_live(update.generation) {
            return;
        }
        match update.data {
            UpdateData::Built => {
                entry.preparation_failures = 0;
                entry.last_failure = None;
                self.transition(id, TaskStatus::Active, TaskTransitionCause::ScenarioReady, None);
            }
            UpdateData::Progress(progress) if entry.status() == TaskStatus::Preparing => {
                entry.progress = Some(progress.clone());
                self.publish(id, EventData::Preparation(progress));
            }
            UpdateData::Progress(_) => {}
            UpdateData::OperationStarted(operation) => {
                self.publish(id, EventData::OperationStarted(operation))
            }
            UpdateData::RunFinished(execution) => self.record(id, execution, true),
            UpdateData::Paused => self.transition(
                id,
                TaskStatus::Paused,
                TaskTransitionCause::Command(TaskCommandKind::Pause),
                None,
            ),
            UpdateData::Resumed => self.transition(
                id,
                TaskStatus::Active,
                TaskTransitionCause::Command(TaskCommandKind::Resume),
                None,
            ),
        }
    }

    fn record(&mut self, id: TaskId, execution: ScenarioExecution, counted: bool) {
        let finished = OperationFinished::from_execution(&execution);
        let entry = self.tasks.entries.get_mut(&id).expect("registered task");
        if counted {
            entry.task.apply_execution(execution);
            entry.task.record_completed_run();
            entry.last_failure = None;
            let runs_in_generation = entry.task.completed_runs() - entry.completed_runs_at_launch;
            if runs_in_generation >= EXECUTION_RECOVERY_RUNS {
                entry.execution_failures = 0;
            }
        } else {
            entry.task.store_execution(execution);
        }
        self.publish(id, EventData::OperationFinished(finished));
    }

    fn exited(&mut self, context: ScenarioContext, exit: ScenarioExit) {
        let id = context.task_id;
        let Some(entry) = self.tasks.entries.get_mut(&id) else {
            return;
        };
        if !entry.is_live(context.generation) {
            return;
        }
        let Execution::Live(run) = std::mem::take(&mut entry.execution) else {
            unreachable!()
        };
        let closing = run.is_closing();
        match exit {
            ScenarioExit::Completed(last_run) => {
                if let Some(execution) = last_run {
                    self.record(id, execution, true);
                }
                let task = &self.tasks.entries[&id].task;
                let cause = match task.run_limit() {
                    Some(RunLimit::Runs(limit)) if task.completed_runs() == limit.get() => {
                        TaskTransitionCause::LimitReached { limit: limit.get() }
                    }
                    _ => TaskTransitionCause::ScenarioCompleted,
                };
                self.transition(id, TaskStatus::Completed, cause, None);
            }
            ScenarioExit::PreparationFailed(error) => {
                self.failure(id, ScenarioFailure::Preparation(*error), closing)
            }
            ScenarioExit::ExecutionFailed(error, execution) => {
                self.record(id, execution, false);
                self.failure(id, ScenarioFailure::Execution(*error), closing);
            }
            ScenarioExit::Panicked { stage, reason } => {
                self.failure(id, ScenarioFailure::Panicked { stage, reason }, closing)
            }
            ScenarioExit::Cancelled => {}
        }
        for command in run.pending {
            if self.stopping
                && !matches!(command, Command::StopTask { .. } | Command::RemoveTask { .. })
            {
                continue;
            }
            self.command(command);
        }
        if self.stopping {
            self.stop_for_shutdown(id);
        }
    }

    fn failure(&mut self, id: TaskId, failure: ScenarioFailure, closing: bool) {
        let entry = self.tasks.entries.get_mut(&id).expect("registered task");
        entry.last_failure = Some(failure.clone());
        if closing {
            return;
        }
        let cause = TaskTransitionCause::Failure(Box::new(failure));
        let (attempt, delay) = if entry.status() == TaskStatus::Preparing {
            entry.preparation_failures = entry.preparation_failures.saturating_add(1);
            let attempt = entry.preparation_failures;
            (attempt, self.restart.delay(attempt))
        } else {
            entry.execution_failures += 1;
            let attempt = entry.execution_failures;
            if attempt >= EXECUTION_FAILURE_LIMIT {
                self.transition(id, TaskStatus::Failed, cause, None);
                return;
            }
            (attempt, EXECUTION_RESTART_DELAY)
        };
        if entry.desired == RunMode::Paused {
            self.transition(id, TaskStatus::Paused, cause, None);
            return;
        }
        let deadline = Instant::now() + delay;
        let plan = RestartPlan {
            attempt,
            scheduled_at: Utc::now() + delay,
        };
        let generation = entry.generation.expect("failed run");
        let tx = self.tx.clone();
        entry.execution = Execution::Backoff(
            self.workers.spawn(
                async move {
                    sleep_until(deadline).await;
                    let _ = tx.send(Command::Respawn {
                        task_id: id,
                        generation,
                        attempt,
                    });
                }
                .in_current_span(),
            ),
        );
        self.transition(id, TaskStatus::Restarting, cause, Some(plan));
    }
}

fn task_id(command: &Command) -> Option<TaskId> {
    match command {
        Command::StartTask { task_id, .. }
        | Command::PauseTask { task_id, .. }
        | Command::ResumeTask { task_id, .. }
        | Command::StopTask { task_id, .. }
        | Command::UpdateTask { task_id, .. }
        | Command::RemoveTask { task_id, .. } => Some(*task_id),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::{num::NonZeroU64, time::Duration};

    use futures_util::poll;
    use tokio::sync::oneshot::error::TryRecvError;

    use super::*;
    use crate::{
        monitor::{
            Monitor, OperationCompletion, OperationContext, OperationId, OperationReport,
            PollSchedule, ScenarioBuildError, ScenarioExecutionError, ScenarioOutcome,
            ScenarioSpec, SnmpGetSpec, runtime::app::DEFAULT_ORDERED_QUEUE_CAPACITY,
        },
        polling::{AttemptConfig, AttemptOutcome, PollOutcome},
        snmp::SnmpError,
    };

    fn config() -> TaskConfig {
        let request = SnmpGetSpec::new(
            "127.0.0.1:161".parse().unwrap(),
            "public".parse().unwrap(),
            None,
            vec![],
        );
        let scenario = ScenarioSpec::snmp_get(
            request,
            PollSchedule::fixed_delay(Duration::from_secs(1)).unwrap(),
            AttemptConfig::try_new(Duration::from_secs(1), 0, Duration::ZERO).unwrap(),
        )
        .unwrap();
        TaskConfig::try_new("test".to_owned(), scenario, 1).unwrap()
    }

    struct ControlledRun {
        actor: Orchestrator,
        handle: MonitorHandle,
        context: ScenarioContext,
        finish: oneshot::Sender<ScenarioExit>,
        dropped: oneshot::Receiver<()>,
    }

    fn empty_orchestrator() -> (Orchestrator, MonitorHandle) {
        Orchestrator::new(
            MonitorId::generate(),
            TaskRegistry::default(),
            Vec::new(),
            broadcast::channel(16).0,
            DEFAULT_ORDERED_QUEUE_CAPACITY,
        )
    }

    fn controlled(limit: RunLimit) -> ControlledRun {
        let (mut actor, handle) = empty_orchestrator();
        let id = actor.tasks.register(config());
        let entry = actor.tasks.entries.get_mut(&id).unwrap();
        entry.task.begin_run(limit);
        let generation = Generation::first();
        let context = ScenarioContext {
            task_id: id,
            generation,
            revision: entry.task.revision(),
        };
        let (finish, outcome) = oneshot::channel();
        let (lifetime, dropped) = oneshot::channel();
        let (mode, _rx) = watch::channel(RunMode::Running);
        entry.generation = Some(generation);
        entry.execution = Execution::Live(Box::new(LiveRun::spawn(
            &mut actor.workers,
            actor.tx.clone(),
            context,
            mode,
            move |stop| async move {
                let _lifetime = lifetime;
                tokio::select! {
                    biased;
                    _ = stop => ScenarioExit::Cancelled,
                    result = outcome => result.expect("test sets the scenario outcome"),
                }
            },
        )));
        actor.transition(id, TaskStatus::Preparing, TaskTransitionCause::InitialStart, None);
        ControlledRun {
            actor,
            handle,
            context,
            finish,
            dropped,
        }
    }

    fn operation_report_fixture() -> OperationReport {
        let fixture = include_str!("../../../../tests/fixtures/monitor_operation.json");
        let event: MonitorEvent = serde_json::from_str(fixture).unwrap();
        let EventData::OperationFinished(operation) = event.data else {
            panic!("operation fixture")
        };
        operation.report().clone()
    }

    fn execution(context: ScenarioContext) -> ScenarioExecution {
        ScenarioExecution::new(
            OperationContext::new(OperationId::new(0), context.generation, context.revision),
            operation_report_fixture(),
        )
    }

    async fn next(actor: &mut Orchestrator) {
        let message = tokio::time::timeout(Duration::from_secs(5), actor.rx.recv())
            .await
            .unwrap()
            .unwrap();
        actor.handle_message(message);
    }

    #[tokio::test(start_paused = true)]
    async fn panic_before_built_uses_preparation_backoff() {
        let ControlledRun {
            mut actor,
            context,
            finish,
            ..
        } = controlled(RunLimit::Unlimited);
        let entry = actor.tasks.entries.get_mut(&context.task_id).unwrap();
        entry.preparation_failures = 1;
        entry.execution_failures = 2;

        assert!(
            finish
                .send(ScenarioExit::Panicked {
                    stage: crate::monitor::PanicStage::Runtime,
                    reason: "preparation panic".to_owned(),
                })
                .is_ok()
        );
        next(&mut actor).await;

        let entry = &actor.tasks.entries[&context.task_id];
        assert_eq!(entry.preparation_failures, 2);
        assert_eq!(entry.execution_failures, 2);
        let transition = entry.snapshot().last_transition.unwrap();
        assert_eq!(transition.current, TaskStatus::Restarting);
        assert_eq!(transition.restart.unwrap().attempt, 2);
        let timer = tokio::time::timeout(Duration::from_millis(1500), actor.rx.recv()).await;
        assert!(timer.is_err());
        next(&mut actor).await;
        assert!(actor.tasks.entries[&context.task_id].is_live(context.generation.next()));
    }

    #[tokio::test(start_paused = true)]
    async fn pause_before_failure_survives_backoff_until_explicit_resume() {
        let ControlledRun {
            mut actor,
            handle,
            context,
            finish,
            ..
        } = controlled(RunLimit::Unlimited);
        let id = context.task_id;
        let mut request = Box::pin(handle.pause_task(id));
        assert!(poll!(&mut request).is_pending());
        next(&mut actor).await;
        request.await.unwrap();
        assert!(
            finish
                .send(ScenarioExit::PreparationFailed(Box::new(ScenarioBuildError::Timeout)))
                .is_ok()
        );
        next(&mut actor).await;
        let snapshot = actor.snapshot().tasks.remove(0);
        assert_eq!(snapshot.status, TaskStatus::Paused);
        assert!(matches!(
            snapshot.last_failure,
            Some(ScenarioFailure::Preparation(ScenarioBuildError::Timeout))
        ));
        tokio::time::advance(Duration::from_secs(120)).await;
        assert!(actor.rx.try_recv().is_err());
        let mut resume = Box::pin(handle.resume_task(id));
        assert!(poll!(&mut resume).is_pending());
        next(&mut actor).await;
        resume.await.unwrap();
        assert!(actor.tasks.entries[&id].is_live(context.generation.next()));
    }

    #[tokio::test]
    async fn final_result_already_in_mailbox_survives_stop() {
        let ControlledRun {
            mut actor,
            handle,
            context,
            finish,
            ..
        } = controlled(RunLimit::Runs(NonZeroU64::MIN));
        let mut events = handle.subscribe();
        assert!(
            finish
                .send(ScenarioExit::Completed(Some(execution(context))))
                .is_ok()
        );
        actor.workers.join_next().await.unwrap().unwrap();
        let mut stop = Box::pin(handle.stop_task(context.task_id));
        assert!(poll!(&mut stop).is_pending());
        next(&mut actor).await;
        next(&mut actor).await;
        stop.await.unwrap();
        let view = actor.snapshot().tasks.remove(0);
        assert_eq!(view.completed_runs, 1);
        assert_eq!(view.status, TaskStatus::Completed);
        assert_eq!(view.result.unwrap().context.generation, context.generation);
        assert!(matches!(events.try_recv().unwrap().data, EventData::OperationFinished(_)));
        assert!(matches!(events.try_recv().unwrap().data, EventData::TaskStateChanged(change)
            if matches!(change.cause, TaskTransitionCause::LimitReached { limit: 1 })));
        assert!(events.try_recv().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn fatal_operation_is_published_and_retained_without_counting_toward_the_limit() {
        let ControlledRun {
            mut actor,
            handle,
            context,
            finish,
            ..
        } = controlled(RunLimit::Runs(NonZeroU64::new(2).unwrap()));
        actor.update_from_scenario(ScenarioUpdate {
            task_id: context.task_id,
            generation: context.generation,
            data: UpdateData::Built,
        });
        actor.record(context.task_id, execution(context), true);
        let before = actor.snapshot().tasks.remove(0);
        let mut events = handle.subscribe();
        let mut failed_report = operation_report_fixture();
        let OperationCompletion::Returned { detail } = &mut failed_report.completion else {
            panic!("expected a returned operation");
        };
        let ScenarioOutcome::SnmpGet(report) = detail.as_mut() else {
            panic!("expected a GET operation");
        };
        let error = SnmpError::InvalidOid("invalid request".to_owned());
        report.outcome = PollOutcome::NonRetryableFailure;
        report.attempts.last_mut().unwrap().outcome = AttemptOutcome::Failed {
            error: error.clone(),
            retryable: false,
        };
        let failed_context =
            OperationContext::new(OperationId::new(1), context.generation, context.revision);
        let failed = ScenarioExecution::new(failed_context, failed_report);
        assert!(
            finish
                .send(ScenarioExit::ExecutionFailed(Box::new(error.into()), failed))
                .is_ok()
        );
        next(&mut actor).await;

        let EventData::OperationFinished(operation) = events.try_recv().unwrap().data else {
            panic!("expected a finished operation");
        };
        assert_eq!(operation.context, failed_context);
        assert!(matches!(
            events.try_recv().unwrap().data, EventData::TaskStateChanged(change)
                if change.current == TaskStatus::Restarting
        ));
        let view = actor.snapshot().tasks.remove(0);
        assert_eq!(actor.tasks.entries[&context.task_id].execution_failures, 1);
        assert_eq!(view.completed_runs, 1);
        assert_eq!(view.metrics, before.metrics);
        let result = view.result.as_ref().unwrap();
        assert_eq!(result.context, failed_context);
        assert!(std::ptr::eq(operation.report(), result.report()));
        let previous = before.result.as_ref().unwrap();
        assert_eq!(view.history[0].context, previous.context);
        assert!(std::ptr::eq(view.history[0].report(), previous.report()));
        assert!(matches!(
            view.last_failure,
            Some(ScenarioFailure::Execution(ScenarioExecutionError::Snmp(
                SnmpError::InvalidOid(reason)
            ))) if reason == "invalid request"
        ));
    }

    #[tokio::test]
    async fn retired_scenario_updates_do_not_publish_events_or_change_results() {
        let ControlledRun {
            mut actor,
            handle,
            context,
            finish: _finish,
            ..
        } = controlled(RunLimit::Unlimited);
        let mut events = handle.subscribe();
        let stale = ScenarioContext {
            generation: context.generation.next(),
            ..context
        };
        actor.update_from_scenario(ScenarioUpdate {
            task_id: stale.task_id,
            generation: stale.generation,
            data: UpdateData::RunFinished(execution(stale)),
        });
        assert!(events.try_recv().is_err());
        assert!(actor.snapshot().tasks[0].result.is_none());

        let mut stop = Box::pin(handle.stop_task(context.task_id));
        assert!(poll!(&mut stop).is_pending());
        next(&mut actor).await;
        next(&mut actor).await;
        stop.await.unwrap();
        assert!(matches!(
            events.try_recv().unwrap().data, EventData::TaskStateChanged(change)
                if change.current == TaskStatus::Stopped
        ));
        actor.update_from_scenario(ScenarioUpdate {
            task_id: context.task_id,
            generation: context.generation,
            data: UpdateData::RunFinished(execution(context)),
        });
        assert!(events.try_recv().is_err());
        assert!(actor.snapshot().tasks[0].result.is_none());
    }

    #[tokio::test]
    async fn removal_waits_for_local_exit_while_another_task_accepts_commands() {
        let ControlledRun {
            mut actor,
            handle,
            context,
            mut dropped,
            finish: _finish,
        } = controlled(RunLimit::Unlimited);
        let mut remove = Box::pin(handle.remove_task(context.task_id));
        let mut add = Box::pin(handle.register_task(config()));
        assert!(poll!(&mut remove).is_pending());
        assert!(poll!(&mut add).is_pending());
        next(&mut actor).await;
        assert!(poll!(&mut remove).is_pending());
        next(&mut actor).await;
        assert_ne!(add.await.unwrap(), context.task_id);
        assert!(poll!(&mut remove).is_pending());
        next(&mut actor).await;
        remove.await.unwrap();
        assert_eq!(dropped.try_recv(), Err(TryRecvError::Closed));
        assert!(!actor.tasks.entries.contains_key(&context.task_id));
    }

    #[tokio::test]
    async fn worker_can_enqueue_exit_with_a_result_before_an_overloaded_actor_reads() {
        let ControlledRun {
            mut actor,
            handle,
            context,
            finish,
            dropped,
        } = controlled(RunLimit::Runs(NonZeroU64::MIN));
        let mut events = handle.subscribe();
        let mut add = Box::pin(handle.register_task(config()));
        assert!(poll!(&mut add).is_pending());
        let capacity = actor.tx.admission_limit();
        for _ in 1..capacity {
            actor
                .tx
                .send(ScenarioUpdate {
                    task_id: context.task_id,
                    generation: context.generation.next(),
                    data: UpdateData::Built,
                })
                .unwrap();
        }
        assert!(
            finish
                .send(ScenarioExit::Completed(Some(execution(context))))
                .is_ok()
        );
        assert!(dropped.await.is_err());
        tokio::time::timeout(Duration::from_secs(5), actor.workers.join_next())
            .await
            .expect("worker sent its exit without the actor reading")
            .unwrap()
            .unwrap();
        assert_eq!(actor.rx.len(), capacity + 1);
        assert_eq!(handle.queue_depth(), capacity + 1);
        assert!(matches!(
            poll!(Box::pin(handle.get_snapshot())),
            std::task::Poll::Ready(Err(MonitorCommandError::QueueFull { capacity: reported }))
                if reported == capacity
        ));

        let runtime = tokio::spawn(actor.run());
        tokio::time::timeout(Duration::from_secs(5), async {
            let id = add.await.unwrap();
            let added = events.recv().await.unwrap();
            assert_eq!(added.metadata.task_id, id);
            assert!(matches!(added.data, EventData::TaskRegistered(_)));
            assert!(
                matches!(events.recv().await.unwrap().data, EventData::OperationFinished(result)
                if result.context.generation == context.generation)
            );
            assert!(
                matches!(events.recv().await.unwrap().data, EventData::TaskStateChanged(change)
                if matches!(change.cause, TaskTransitionCause::LimitReached { limit: 1 }))
            );
            assert_eq!(handle.get_snapshot().await.unwrap().tasks.len(), 2);
            handle.shutdown().await.unwrap();
            runtime.await.unwrap();
        })
        .await
        .unwrap();
        assert!(matches!(events.try_recv(), Err(broadcast::error::TryRecvError::Closed)));
    }

    #[tokio::test]
    async fn running_monitor_returns_the_default_and_custom_admission_limits() {
        let monitors = [
            (Monitor::new(), 512),
            (Monitor::new().with_ordered_queue_capacity(4).unwrap(), 4),
        ];
        for (monitor, limit) in monitors {
            let running = monitor.spawn();
            let handle = running.handle();
            assert_eq!(handle.queue_depth(), 0);
            for _ in 1..limit {
                assert!(poll!(Box::pin(handle.get_snapshot())).is_pending());
            }
            let mut last_accepted = Box::pin(handle.get_snapshot());
            assert!(poll!(&mut last_accepted).is_pending());
            assert_eq!(handle.queue_depth(), limit);
            assert!(matches!(
                poll!(Box::pin(handle.get_snapshot())),
                std::task::Poll::Ready(Err(MonitorCommandError::QueueFull { capacity }))
                    if capacity == limit
            ));
            assert_eq!(handle.queue_depth(), limit);
            tokio::time::timeout(Duration::from_secs(5), async {
                last_accepted.await.unwrap();
                assert_eq!(handle.queue_depth(), 0);
                handle.get_snapshot().await.unwrap();
                running.shutdown().await.unwrap();
            })
            .await
            .unwrap();
            assert!(matches!(handle.get_snapshot().await, Err(MonitorCommandError::ChannelClosed)));
        }
    }

    #[tokio::test]
    async fn explicit_shutdown_is_accepted_at_the_request_limit() {
        let running = Monitor::new()
            .with_ordered_queue_capacity(1)
            .unwrap()
            .spawn();
        let handle = running.handle();
        let mut snapshot = Box::pin(handle.get_snapshot());
        assert!(poll!(&mut snapshot).is_pending());

        tokio::time::timeout(Duration::from_secs(5), running.shutdown())
            .await
            .unwrap()
            .unwrap();
        snapshot.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn queued_restart_from_before_pause_cannot_replace_a_resumed_run() {
        let ControlledRun {
            mut actor,
            handle,
            context,
            finish,
            ..
        } = controlled(RunLimit::Unlimited);
        let id = context.task_id;
        assert!(
            finish
                .send(ScenarioExit::PreparationFailed(Box::new(ScenarioBuildError::Timeout)))
                .is_ok()
        );
        next(&mut actor).await;
        assert_eq!(actor.tasks.entries[&id].status(), TaskStatus::Restarting);
        let timer = actor.rx.recv().await.unwrap();
        assert!(
            matches!(&timer.message, Message::Command(command) if matches!(**command, Command::Respawn { .. }))
        );
        let mut pause = Box::pin(handle.pause_task(id));
        let mut resume = Box::pin(handle.resume_task(id));
        assert!(poll!(&mut pause).is_pending());
        assert!(poll!(&mut resume).is_pending());
        next(&mut actor).await;
        next(&mut actor).await;
        pause.await.unwrap();
        resume.await.unwrap();
        assert!(actor.tasks.entries[&id].is_live(context.generation.next()));
        actor.handle_message(timer);
        assert!(actor.tasks.entries[&id].is_live(context.generation.next()));
    }

    #[tokio::test]
    async fn shutdown_finishes_pending_stop_and_closes_deferred_start() {
        let ControlledRun {
            actor,
            handle,
            context,
            dropped,
            finish: _finish,
        } = controlled(RunLimit::Unlimited);
        let id = context.task_id;
        let mut events = handle.subscribe();
        let mut stop = Box::pin(handle.stop_task(id));
        let mut start = Box::pin(handle.start_task(id, RunLimit::Unlimited));
        let mut shutdown = Box::pin(handle.shutdown());
        assert!(poll!(&mut stop).is_pending());
        assert!(poll!(&mut start).is_pending());
        assert!(poll!(&mut shutdown).is_pending());
        let runtime = tokio::spawn(actor.run());
        shutdown.await.unwrap();
        stop.await.unwrap();
        assert!(matches!(start.await, Err(MonitorCommandError::ChannelClosed)));
        runtime.await.unwrap();
        assert!(dropped.await.is_err());
        assert!(
            matches!(events.recv().await.unwrap().data, EventData::TaskStateChanged(change) if change.current == TaskStatus::Stopped)
        );
        assert!(matches!(events.recv().await, Err(broadcast::error::RecvError::Closed)));
    }

    #[tokio::test]
    async fn independent_scenario_completion_releases_an_unlimited_task() {
        let ControlledRun {
            mut actor,
            context,
            finish,
            ..
        } = controlled(RunLimit::Unlimited);
        assert!(finish.send(ScenarioExit::Completed(None)).is_ok());
        next(&mut actor).await;
        let view = actor.snapshot().tasks.remove(0);
        assert_eq!(view.status, TaskStatus::Completed);
        assert!(matches!(
            view.last_transition.unwrap().cause,
            TaskTransitionCause::ScenarioCompleted
        ));
        assert_eq!(view.completed_runs, 0);
        assert!(!actor.tasks.entries[&context.task_id].is_live(context.generation));
    }

    #[tokio::test]
    async fn shutdown_rejects_queued_commands_and_leaves_pending_events_for_subscribers() {
        let (actor, handle) = empty_orchestrator();
        let mut events = handle.subscribe();
        let mut first = Box::pin(handle.register_task(config()));
        let mut second = Box::pin(handle.register_task(config()));
        let mut shutdown = Box::pin(handle.shutdown());
        let mut snapshot = Box::pin(handle.get_snapshot());
        assert!(poll!(&mut first).is_pending());
        assert!(poll!(&mut second).is_pending());
        assert!(poll!(&mut shutdown).is_pending());
        assert!(poll!(&mut snapshot).is_pending());
        assert_eq!(handle.queue_depth(), 4);

        let runtime = tokio::spawn(actor.run());
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(5), snapshot)
                .await
                .unwrap(),
            Err(MonitorCommandError::ChannelClosed)
        ));
        shutdown.await.unwrap();
        runtime.await.unwrap();
        assert_eq!(handle.queue_depth(), 0);
        for id in [first.await.unwrap(), second.await.unwrap()] {
            assert_eq!(events.try_recv().unwrap().metadata.task_id, id);
        }
        assert!(matches!(events.try_recv(), Err(broadcast::error::TryRecvError::Closed)));
    }
}
