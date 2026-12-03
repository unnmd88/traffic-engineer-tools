use tokio::sync::oneshot;

use crate::monitor::{
    Generation, MonitorCommandError, MonitorSnapshot, MonitorSubscription, RunLimit, TaskConfig,
    TaskId,
};

pub(super) enum Command {
    RegisterTask {
        config: TaskConfig,
        reply: oneshot::Sender<TaskId>,
    },
    AddAndStartTask {
        config: TaskConfig,
        limit: RunLimit,
        reply: oneshot::Sender<TaskId>,
    },
    RemoveTask {
        task_id: TaskId,
        reply: oneshot::Sender<Result<(), MonitorCommandError>>,
    },
    StartTask {
        task_id: TaskId,
        limit: RunLimit,
        reply: oneshot::Sender<Result<(), MonitorCommandError>>,
    },
    PauseTask {
        task_id: TaskId,
        reply: oneshot::Sender<Result<(), MonitorCommandError>>,
    },
    ResumeTask {
        task_id: TaskId,
        reply: oneshot::Sender<Result<(), MonitorCommandError>>,
    },
    StopTask {
        task_id: TaskId,
        reply: oneshot::Sender<Result<(), MonitorCommandError>>,
    },
    UpdateTask {
        task_id: TaskId,
        spec: TaskConfig,
        reply: oneshot::Sender<Result<(), MonitorCommandError>>,
    },
    GetSnapshot {
        reply: oneshot::Sender<MonitorSnapshot>,
    },
    SubscribeWithSnapshot {
        reply: oneshot::Sender<MonitorSubscription>,
    },
    Shutdown {
        reply: oneshot::Sender<()>,
    },
    Respawn {
        task_id: TaskId,
        generation: Generation,
        attempt: u32,
    },
}
