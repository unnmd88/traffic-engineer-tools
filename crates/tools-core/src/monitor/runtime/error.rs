use std::sync::Arc;

use thiserror::Error;

use crate::monitor::task::{TaskId, TaskStatus};

#[derive(Error, Debug, Clone)]
pub enum MonitorError {
    #[error(transparent)]
    Command(#[from] MonitorCommandError),
    #[error("monitor runtime failed: {0}")]
    Runtime(#[source] Arc<tokio::task::JoinError>),
    /// The ordered monitor stopped after exhausting its command and report queue.
    #[error("ordered monitor queue is full (capacity: {capacity} messages)")]
    QueueFull {
        /// The number of slots in the ordered monitor queue.
        capacity: usize,
    },
}

#[derive(Error, Debug, Clone)]
pub enum MonitorCommandError {
    #[error("task not found: {0}")]
    TaskNotFound(TaskId),
    /// A new limit requires a new execution after the current one ends.
    #[error("task {0} is already running with a different limit")]
    TaskAlreadyRunning(TaskId),
    /// The current execution must end before its task configuration can change.
    #[error("cannot update configuration of task {task_id} while its status is {status}")]
    TaskUpdateWhileRunning {
        /// The task whose configuration was rejected.
        task_id: TaskId,
        /// The task's status when the update was checked.
        status: TaskStatus,
    },
    /// The monitor rejected the command before enqueueing it because the queue saturated.
    #[error("monitor rejected the command due to queue saturation (capacity: {capacity} messages)")]
    QueueFull {
        /// The number of slots in the command and report queue.
        capacity: usize,
    },
    /// The monitor's command channel is closed or the response was dropped.
    #[error("monitor command channel closed")]
    ChannelClosed,
}
