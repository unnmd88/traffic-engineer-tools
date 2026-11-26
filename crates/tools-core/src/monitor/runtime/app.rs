use serde::{Deserialize, Serialize};

use std::{num::NonZeroUsize, sync::Arc};

use derive_more::Display;
use tokio::{
    sync::{broadcast, mpsc::error::TrySendError, oneshot},
    task::JoinHandle,
};
use uuid::Uuid;

use crate::monitor::{
    channel::ChannelSender,
    event::MonitorEvent,
    runtime::{
        command::Command,
        error::{MonitorCommandError, MonitorError},
        orchestrator::{Orchestrator, QueuedMessage},
        restart_policy::RestartPolicy,
    },
    snapshot::MonitorSnapshot,
    task::{RunLimit, TaskConfig, TaskId},
};

#[derive(Clone, Copy, Debug, Display, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MonitorId(Uuid);

impl MonitorId {
    pub fn generate() -> Self {
        Self(Uuid::new_v4())
    }
}

pub struct MonitorConfig {
    pub restart: RestartPolicy,
    /// Capacity of the command and report queue used by [`Monitor::new`].
    /// Defaults to 4096 messages.
    pub ordered_queue_capacity: NonZeroUsize,
}

impl Default for MonitorConfig {
    fn default() -> Self {
        Self {
            restart: RestartPolicy::default(),
            ordered_queue_capacity: NonZeroUsize::new(4096).unwrap(),
        }
    }
}

/// A task to register and start automatically when the monitor is spawned.
#[derive(Clone, Debug)]
pub struct InitialTask {
    /// The task to register before the monitor starts.
    pub config: TaskConfig,
    /// The limit to use for the automatic start.
    pub limit: RunLimit,
}

/// A prepared monitor, before it is started.
///
/// `Monitor::new` is synchronous, assigns ids to the initial tasks, and does
/// not touch the network. Subscribe before [`Monitor::spawn`] to receive startup
/// events through the bounded event stream.
///
/// # Example
///
/// ```
/// use tools_core::monitor::{MonitorConfig, Monitor};
///
/// let monitor = Monitor::new(MonitorConfig::default(), vec![]);
/// let sub = monitor.subscribe_with_snapshot();
/// assert_eq!(sub.snapshot.tasks.len(), 0);
/// ```
#[must_use]
pub struct Monitor {
    orchestrator: Orchestrator,
    handle: MonitorHandle,
    task_ids: Vec<TaskId>,
}

/// A cloneable client for a running monitor.
///
/// Queued requests can fail with [`MonitorCommandError::QueueFull`] when the
/// command and report queue saturates and the monitor starts shutting down.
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
    join: JoinHandle<Result<(), MonitorError>>,
}

/// A monitor snapshot paired with the subsequent event stream.
#[derive(Debug)]
pub struct MonitorSubscription {
    /// The state captured when the subscription was opened.
    pub snapshot: MonitorSnapshot,
    /// The receiver for events published from the snapshot's sequence boundary.
    pub events: broadcast::Receiver<MonitorEvent>,
}

impl Monitor {
    /// Prepares the monitor and its command and report queue.
    ///
    /// # Panics
    ///
    /// Panics if the queue capacity exceeds [`tokio::sync::Semaphore::MAX_PERMITS`].
    pub fn new(config: MonitorConfig, tasks: Vec<InitialTask>) -> Self {
        let id = MonitorId::generate();
        let (orchestrator, handle, task_ids) = Orchestrator::new(id, config, tasks);
        Self {
            orchestrator,
            handle,
            task_ids,
        }
    }

    pub const fn id(&self) -> &MonitorId {
        self.handle.id()
    }

    pub fn task_ids(&self) -> &[TaskId] {
        &self.task_ids
    }

    pub fn subscribe(&self) -> broadcast::Receiver<MonitorEvent> {
        self.handle.subscribe()
    }

    pub fn subscribe_with_snapshot(&self) -> MonitorSubscription {
        MonitorSubscription {
            snapshot: self.orchestrator.snapshot(),
            events: self.subscribe(),
        }
    }

    pub fn spawn(self) -> RunningMonitor {
        RunningMonitor {
            handle: self.handle,
            join: tokio::spawn(self.orchestrator.run()),
        }
    }
}

impl RunningMonitor {
    pub fn handle(&self) -> MonitorHandle {
        self.handle.clone()
    }

    /// Requests shutdown and returns the monitor's outcome after its workers have exited.
    ///
    /// A monitor that stopped on queue saturation returns [`MonitorError::QueueFull`].
    pub async fn shutdown(mut self) -> Result<(), MonitorError> {
        let result = self.handle.shutdown().await;
        (&mut self.join)
            .await
            .map_err(|error| MonitorError::Runtime(Arc::new(error)))??;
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

    pub async fn add_task(&self, spec: TaskConfig) -> Result<TaskId, MonitorCommandError> {
        self.request(|reply| Command::AddTask { spec, reply })
            .await?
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

    /// Replaces the configuration of an idle, stopped, or completed task.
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
        self.request(|reply| Command::Shutdown { reply }).await
    }

    async fn request<T>(
        &self,
        build: impl FnOnce(oneshot::Sender<T>) -> Command,
    ) -> Result<T, MonitorCommandError> {
        let (reply, response) = oneshot::channel();
        self.cmd_tx
            .send_while_running(build(reply))
            .map_err(|error| match error {
                TrySendError::Full(()) => MonitorCommandError::QueueFull {
                    capacity: self.cmd_tx.max_capacity(),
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
            runtime::{InitialTask, Monitor, MonitorConfig, error::MonitorCommandError},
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
        let monitor = Monitor::new(
            MonitorConfig::default(),
            ["first", "second"]
                .into_iter()
                .map(|name| InitialTask {
                    config: spec(name),
                    limit: RunLimit::Unlimited,
                })
                .collect(),
        );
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
        assert_eq!(monitor.task_ids(), ids);
        assert_ne!(ids[0], ids[1]);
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
        let monitor = Monitor::new(MonitorConfig::default(), vec![]);
        let mut subscription = monitor.subscribe_with_snapshot();
        let running = monitor.spawn();
        let handle = running.handle();
        let other = handle.clone();

        let id = other.add_task(spec("first")).await.unwrap();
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
        let monitor = Monitor::new(MonitorConfig::default(), vec![]);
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
        let running = Monitor::new(MonitorConfig::default(), vec![]).spawn();
        let handle = running.handle();
        let first = handle.add_task(spec("first")).await.unwrap();
        let second = handle.add_task(spec("second")).await.unwrap();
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
        let running = Monitor::new(MonitorConfig::default(), vec![]).spawn();
        let handle = running.handle();
        let id = handle.add_task(spec("t-1")).await.unwrap();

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
