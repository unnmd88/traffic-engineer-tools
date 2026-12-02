use serde::{Deserialize, Serialize};

use std::sync::Arc;

use derive_more::Display;
use tokio::{
    sync::{Semaphore, broadcast, mpsc::error::TrySendError, oneshot},
    task::JoinHandle,
};
use uuid::Uuid;

use crate::monitor::{
    channel::ChannelSender,
    event::MonitorEvent,
    runtime::{
        command::Command,
        error::{MonitorCommandError, MonitorConfigError, MonitorError},
        orchestrator::{Orchestrator, QueuedMessage, TaskRegistry},
    },
    snapshot::MonitorSnapshot,
    task::{RunLimit, TaskConfig, TaskId},
};

pub(super) const DEFAULT_ORDERED_QUEUE_CAPACITY: usize = 512;
const EVENT_CAPACITY: usize = 1024;

#[derive(Clone, Copy, Debug, Display, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MonitorId(Uuid);

impl MonitorId {
    pub fn generate() -> Self {
        Self(Uuid::new_v4())
    }
}

/// A prepared monitor, before it is started.
///
/// Preparation is synchronous and performs no network I/O.
/// Use [`Monitor::add_initial_task`] or [`Monitor::add_initial_tasks`] to register tasks
/// that start automatically at [`Monitor::spawn`]. Subscribe before spawning to observe
/// startup events.
///
/// # Example
///
/// ```
/// use tools_core::monitor::Monitor;
///
/// # fn main() -> Result<(), tools_core::monitor::MonitorConfigError> {
/// let monitor = Monitor::new().with_ordered_queue_capacity(8192)?;
/// let sub = monitor.subscribe_with_snapshot();
/// assert!(sub.snapshot.tasks.is_empty());
/// # Ok(())
/// # }
/// ```
#[must_use]
pub struct Monitor {
    id: MonitorId,
    tasks: TaskRegistry,
    initial: Vec<(TaskId, RunLimit)>,
    events: broadcast::Sender<MonitorEvent>,
    ordered_queue_capacity: usize,
}

/// A cloneable client for a running monitor.
///
/// Queued requests can fail with [`MonitorCommandError::QueueFull`] when the
/// queue is at or above its admission limit. The rejected request was not
/// enqueued and can be retried. The monitor continues processing work.
/// [`MonitorCommandError::ChannelClosed`] indicates a closed channel or a dropped reply.
#[derive(Clone)]
pub struct MonitorHandle {
    id: MonitorId,
    cmd_tx: ChannelSender<QueuedMessage>,
    live_tx: broadcast::WeakSender<MonitorEvent>,
}

#[must_use]
pub struct RunningMonitor {
    handle: MonitorHandle,
    join: JoinHandle<()>,
}

/// A monitor snapshot paired with the subsequent event stream.
///
/// The bounded stream publishes in sequence order without waiting for receivers.
/// A lagging receiver reports the number of skipped events. Use
/// [`MonitorHandle::subscribe_with_snapshot`] to recover the current state.
#[derive(Debug)]
pub struct MonitorSubscription {
    /// The state captured when the subscription was opened.
    pub snapshot: MonitorSnapshot,
    /// The receiver for events published from the snapshot's sequence boundary.
    pub events: broadcast::Receiver<MonitorEvent>,
}

impl Monitor {
    /// Prepares an empty monitor with default settings. Works outside a Tokio runtime.
    pub fn new() -> Self {
        let (events, _) = broadcast::channel(EVENT_CAPACITY);
        Self {
            id: MonitorId::generate(),
            tasks: TaskRegistry::default(),
            initial: Vec::new(),
            events,
            ordered_queue_capacity: DEFAULT_ORDERED_QUEUE_CAPACITY,
        }
    }

    /// Sets the admission limit for requests in the shared command and report queue.
    ///
    /// The default limit is 512 messages. Worker reports and exits can still enter
    /// the queue at this limit and are handled in their original order.
    ///
    /// # Errors
    ///
    /// Returns [`MonitorConfigError::InvalidOrderedQueueCapacity`] if the
    /// capacity is zero or exceeds the supported maximum.
    pub fn with_ordered_queue_capacity(
        mut self,
        capacity: usize,
    ) -> Result<Self, MonitorConfigError> {
        let max = Semaphore::MAX_PERMITS;
        if !(1..=max).contains(&capacity) {
            return Err(MonitorConfigError::InvalidOrderedQueueCapacity { capacity, max });
        }
        self.ordered_queue_capacity = capacity;
        Ok(self)
    }

    /// Returns the identity shared with the running monitor and its events.
    pub const fn id(&self) -> &MonitorId {
        &self.id
    }

    /// Registers a task for automatic startup and returns its identifier.
    ///
    /// The task appears idle in snapshots until [`Monitor::spawn`].
    pub fn add_initial_task(&mut self, config: TaskConfig, limit: RunLimit) -> TaskId {
        let id = self.tasks.register(config);
        self.initial.push((id, limit));
        id
    }

    /// Registers tasks for automatic startup and returns their identifiers in input order.
    ///
    /// Like [`Monitor::add_initial_task`], this works synchronously before [`Monitor::spawn`].
    pub fn add_initial_tasks(
        &mut self,
        tasks: impl IntoIterator<Item = (TaskConfig, RunLimit)>,
    ) -> Vec<TaskId> {
        tasks
            .into_iter()
            .map(|(config, limit)| self.add_initial_task(config, limit))
            .collect()
    }

    /// Subscribes to the bounded event stream before startup.
    pub fn subscribe(&self) -> broadcast::Receiver<MonitorEvent> {
        self.events.subscribe()
    }

    /// Captures the prepared tasks and subscribes to events from startup.
    pub fn subscribe_with_snapshot(&self) -> MonitorSubscription {
        MonitorSubscription {
            snapshot: self.tasks.snapshot(self.id, 0),
            events: self.subscribe(),
        }
    }

    /// Starts the monitor and schedules its initial tasks for preparation.
    ///
    /// # Panics
    ///
    /// Panics when called outside a Tokio runtime.
    pub fn spawn(self) -> RunningMonitor {
        let (orchestrator, handle) = Orchestrator::new(
            self.id,
            self.tasks,
            self.initial,
            self.events,
            self.ordered_queue_capacity,
        );
        RunningMonitor {
            handle,
            join: tokio::spawn(orchestrator.run()),
        }
    }
}

impl Default for Monitor {
    fn default() -> Self {
        Self::new()
    }
}

impl RunningMonitor {
    pub fn handle(&self) -> MonitorHandle {
        self.handle.clone()
    }

    /// Requests shutdown and returns the monitor's outcome after its workers have exited.
    ///
    /// The shutdown request can be enqueued even when the queue is at its admission limit.
    pub async fn shutdown(mut self) -> Result<(), MonitorError> {
        let result = self.handle.shutdown().await;
        (&mut self.join)
            .await
            .map_err(|error| MonitorError::Runtime(Arc::new(error)))?;
        result.map_err(MonitorError::from)
    }
}

impl Drop for RunningMonitor {
    fn drop(&mut self) {
        self.join.abort();
    }
}

impl MonitorHandle {
    pub(super) fn new(
        id: MonitorId,
        cmd_tx: ChannelSender<QueuedMessage>,
        live_tx: broadcast::WeakSender<MonitorEvent>,
    ) -> Self {
        Self {
            id,
            cmd_tx,
            live_tx,
        }
    }

    pub const fn id(&self) -> &MonitorId {
        &self.id
    }

    /// Returns the current depth of the shared command and report queue.
    ///
    /// This count includes messages being enqueued and excludes the message
    /// the orchestrator is processing. It can change between calls and can exceed
    /// the admission limit through worker reports.
    ///
    /// This observation needs no queue slot and returns zero after the monitor exits.
    pub fn queue_depth(&self) -> usize {
        self.cmd_tx.depth()
    }

    /// Registers an idle task and returns its ID. Use [`Self::start_task`] to start it.
    ///
    /// # Errors
    ///
    /// See [`MonitorHandle`] for errors common to queued requests.
    pub async fn register_task(&self, config: TaskConfig) -> Result<TaskId, MonitorCommandError> {
        self.request(|reply| Command::RegisterTask { config, reply })
            .await
    }

    /// Registers a task and starts its preparation in a single command.
    ///
    /// The reply returns the task ID after the `TaskRegistered` event and the transition to
    /// `Preparing` have been published. Preparation continues in the background. Subscribe
    /// with [`Self::subscribe`] before calling this method to observe startup events.
    ///
    /// # Errors
    ///
    /// See [`MonitorHandle`] for errors common to queued requests.
    pub async fn add_and_start_task(
        &self,
        config: TaskConfig,
        limit: RunLimit,
    ) -> Result<TaskId, MonitorCommandError> {
        self.request(|reply| Command::AddAndStartTask {
            config,
            limit,
            reply,
        })
        .await
    }

    /// Removes the task, waiting for local scenario exit and publication of finished results.
    pub async fn remove_task(&self, task_id: TaskId) -> Result<(), MonitorCommandError> {
        self.request(|reply| Command::RemoveTask { task_id, reply })
            .await?
    }

    /// Starts an idle or terminal task with a new run limit and a fresh count.
    ///
    /// The reply confirms that a start was requested; preparation runs in the background.
    /// Repeating a start with the same limit leaves an ongoing execution in place.
    /// A different limit returns [`MonitorCommandError::TaskAlreadyRunning`].
    pub async fn start_task(
        &self,
        task_id: TaskId,
        limit: RunLimit,
    ) -> Result<(), MonitorCommandError> {
        self.request(|reply| Command::StartTask {
            task_id,
            limit,
            reply,
        })
        .await?
    }

    /// Requests pause. A live scenario applies it between operations and reports
    /// the transition to `Paused`. A later resume request can supersede it.
    pub async fn pause_task(&self, task_id: TaskId) -> Result<(), MonitorCommandError> {
        self.request(|reply| Command::PauseTask { task_id, reply })
            .await?
    }

    /// Requests resumption, including when a live scenario has yet to apply
    /// its requested pause. A live scenario reports the transition to `Active`
    /// when resumption changes its applied mode.
    pub async fn resume_task(&self, task_id: TaskId) -> Result<(), MonitorCommandError> {
        self.request(|reply| Command::ResumeTask { task_id, reply })
            .await?
    }

    /// Stops the current execution and waits for its local scenario to finish.
    ///
    /// Finished results are published before the reply, and pending automatic restarts
    /// are invalidated. An already-sent device request may still take effect.
    /// An idle or terminal task keeps its current status.
    ///
    /// # Errors
    ///
    /// Returns [`MonitorCommandError::TaskNotFound`] for an unknown task.
    /// See [`MonitorHandle`] for errors common to queued requests.
    pub async fn stop_task(&self, task_id: TaskId) -> Result<(), MonitorCommandError> {
        self.request(|reply| Command::StopTask { task_id, reply })
            .await?
    }

    /// Replaces the configuration of an idle, stopped, completed, or failed task.
    ///
    /// The new revision is used at the next start. Previous results keep their
    /// original revision and history is retained up to the new configured depth.
    ///
    /// # Errors
    ///
    /// Returns [`MonitorCommandError::TaskUpdateWhileRunning`] during preparation,
    /// active execution, pause, or automatic restart. An unknown task returns
    /// [`MonitorCommandError::TaskNotFound`]. See [`MonitorHandle`] for errors
    /// common to queued requests.
    pub async fn update_task(
        &self,
        task_id: TaskId,
        spec: TaskConfig,
    ) -> Result<(), MonitorCommandError> {
        self.request(|reply| Command::UpdateTask {
            task_id,
            spec,
            reply,
        })
        .await?
    }

    pub async fn get_snapshot(&self) -> Result<MonitorSnapshot, MonitorCommandError> {
        self.request(|reply| Command::GetSnapshot { reply }).await
    }

    pub fn subscribe(&self) -> broadcast::Receiver<MonitorEvent> {
        self.live_tx.upgrade().map_or_else(
            || {
                let (_, events) = broadcast::channel(1);
                events
            },
            |sender| sender.subscribe(),
        )
    }

    pub async fn subscribe_with_snapshot(
        &self,
    ) -> Result<MonitorSubscription, MonitorCommandError> {
        self.request(|reply| Command::SubscribeWithSnapshot { reply })
            .await
    }

    pub(super) async fn shutdown(&self) -> Result<(), MonitorCommandError> {
        let (reply, response) = oneshot::channel();
        self.cmd_tx
            .send(Command::Shutdown { reply })
            .map_err(|_| MonitorCommandError::ChannelClosed)?;
        response
            .await
            .map_err(|_| MonitorCommandError::ChannelClosed)
    }

    async fn request<T>(
        &self,
        build: impl FnOnce(oneshot::Sender<T>) -> Command,
    ) -> Result<T, MonitorCommandError> {
        let (reply, response) = oneshot::channel();
        self.cmd_tx
            .try_send_request(build(reply))
            .map_err(|error| match error {
                TrySendError::Full(()) => MonitorCommandError::QueueFull {
                    capacity: self.cmd_tx.admission_limit(),
                },
                TrySendError::Closed(()) => MonitorCommandError::ChannelClosed,
            })?;
        response
            .await
            .map_err(|_| MonitorCommandError::ChannelClosed)
    }
}

#[cfg(test)]
mod tests {
    use tokio::{
        sync::broadcast,
        time::{Duration, timeout},
    };

    use crate::{
        monitor::{
            event::EventData,
            runtime::{Monitor, error::MonitorCommandError},
            scenario::{PollSchedule, ScenarioSpec, SnmpGetScenarioSpec},
            task::{RunLimit, TaskConfig, TaskStatus},
        },
        polling::AttemptConfig,
        snmp::SnmpGetSpec,
    };

    fn spec(name: &str) -> TaskConfig {
        let request =
            SnmpGetSpec::from_raw("127.0.0.1".to_string(), 161, "public".to_string(), None, vec![])
                .unwrap();
        let attempt =
            AttemptConfig::try_new(Duration::from_millis(100), 0, Duration::from_millis(0))
                .unwrap();
        let scenario = ScenarioSpec::SnmpGet(
            SnmpGetScenarioSpec::try_new(
                request,
                PollSchedule::FixedDelay {
                    delay: Duration::from_secs(1),
                },
                attempt,
            )
            .unwrap(),
        );
        TaskConfig::try_new(name.to_string(), scenario, 3).unwrap()
    }

    #[test]
    fn construction_prepares_tasks_without_a_tokio_runtime() {
        let mut monitor = Monitor::new();
        let first = monitor.add_initial_task(spec("first"), RunLimit::Unlimited);
        let second = monitor.add_initial_task(spec("second"), RunLimit::Unlimited);
        let mut subscription = monitor.subscribe_with_snapshot();
        assert_eq!(subscription.snapshot.monitor_id, *monitor.id());
        assert_eq!(subscription.snapshot.next_seq, 0);
        assert_eq!(subscription.snapshot.tasks.len(), 2);
        assert_eq!(
            subscription.snapshot.tasks[0]
                .configuration
                .description
                .name,
            "first"
        );
        assert_eq!(
            subscription.snapshot.tasks[1]
                .configuration
                .description
                .name,
            "second"
        );
        let ids: Vec<_> = subscription
            .snapshot
            .tasks
            .iter()
            .map(|task| task.id)
            .collect();
        assert_eq!(ids, [first, second]);
        assert_ne!(first, second);
        assert!(
            subscription
                .snapshot
                .tasks
                .iter()
                .all(|task| task.status == TaskStatus::Idle)
        );
        assert!(matches!(
            subscription.events.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));

        drop(monitor);
        assert!(matches!(
            subscription.events.try_recv(),
            Err(broadcast::error::TryRecvError::Closed)
        ));
    }

    #[tokio::test]
    async fn subscription_before_spawn_observes_commands_from_cloned_handles() {
        let monitor = Monitor::new();
        let mut subscription = monitor.subscribe_with_snapshot();
        let running = monitor.spawn();
        let handle = running.handle();
        let other = handle.clone();

        let id = other.register_task(spec("first")).await.unwrap();
        let added = subscription.events.recv().await.unwrap();
        assert_eq!(added.metadata.seq, subscription.snapshot.next_seq);
        assert_eq!(added.metadata.monitor_id, subscription.snapshot.monitor_id);
        assert_eq!(added.metadata.task_id, id);
        assert!(matches!(added.data, EventData::TaskRegistered(_)));
        assert_eq!(handle.get_snapshot().await.unwrap().tasks[0].id, id);

        handle.remove_task(id).await.unwrap();
        assert!(other.get_snapshot().await.unwrap().tasks.is_empty());
        assert!(matches!(subscription.events.recv().await.unwrap().data, EventData::TaskRemoved));
        running.shutdown().await.unwrap();

        assert!(matches!(
            subscription.events.recv().await,
            Err(broadcast::error::RecvError::Closed)
        ));
        assert!(matches!(other.get_snapshot().await, Err(MonitorCommandError::ChannelClosed)));
    }

    #[tokio::test]
    async fn dropping_running_monitor_closes_events_with_handles_alive() {
        let monitor = Monitor::new();
        let mut events = monitor.subscribe();
        let running = monitor.spawn();
        let handle = running.handle();
        handle.get_snapshot().await.unwrap();

        drop(running);
        timeout(Duration::from_secs(1), async {
            assert!(matches!(events.recv().await, Err(broadcast::error::RecvError::Closed)));
            assert!(matches!(handle.get_snapshot().await, Err(MonitorCommandError::ChannelClosed)));
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn subscription_returns_all_registered_tasks_before_the_next_event() {
        let running = Monitor::new().spawn();
        let handle = running.handle();
        let first = handle.register_task(spec("first")).await.unwrap();
        let second = handle.register_task(spec("second")).await.unwrap();
        let mut subscription = handle.subscribe_with_snapshot().await.unwrap();
        assert_eq!(subscription.snapshot.monitor_id, *handle.id());
        assert_eq!(subscription.snapshot.next_seq, 2);
        assert_eq!(subscription.snapshot.tasks.len(), 2);
        assert_eq!(subscription.snapshot.tasks[0].id, first);
        assert_eq!(subscription.snapshot.tasks[1].id, second);
        assert!(subscription.events.try_recv().is_err());

        handle.remove_task(first).await.unwrap();
        let event = subscription.events.recv().await.unwrap();
        assert_eq!(event.metadata.seq, subscription.snapshot.next_seq);
        assert_eq!(event.metadata.task_id, first);
        running.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn add_then_snapshot_then_remove() {
        let running = Monitor::new().spawn();
        let handle = running.handle();
        let id = handle.register_task(spec("t-1")).await.unwrap();

        let snap = handle.get_snapshot().await.unwrap();
        assert_eq!(snap.tasks.len(), 1);
        assert_eq!(snap.tasks[0].id, id);
        assert_eq!(snap.tasks[0].status, TaskStatus::Idle);

        handle.remove_task(id).await.unwrap();
        let snap = handle.get_snapshot().await.unwrap();
        assert!(snap.tasks.is_empty());
        running.shutdown().await.unwrap();
    }
}
