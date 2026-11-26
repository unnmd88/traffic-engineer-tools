use crate::monitor::{
    EventData, MonitorEvent, OperationFinished, ScenarioFailure, TaskTransitionCause,
};

pub(super) fn log_event(event: &MonitorEvent) {
    let metadata = &event.metadata;
    match &event.data {
        EventData::TaskStateChanged(transition) => match &transition.cause {
            TaskTransitionCause::Failure(failure) => match failure.as_ref() {
                ScenarioFailure::Panicked { .. } => tracing::error!(
                    monitor_id = %metadata.monitor_id,
                    task_id = metadata.task_id.0,
                    generation = ?metadata.generation,
                    revision = metadata.revision.0,
                    seq = metadata.seq,
                    ?transition,
                    "task state changed after a scenario panic"
                ),
                _ => tracing::warn!(
                    monitor_id = %metadata.monitor_id,
                    task_id = metadata.task_id.0,
                    generation = ?metadata.generation,
                    revision = metadata.revision.0,
                    seq = metadata.seq,
                    ?transition,
                    "task state changed after a scenario failure"
                ),
            },
            _ => tracing::info!(
                monitor_id = %metadata.monitor_id,
                task_id = metadata.task_id.0,
                generation = ?metadata.generation,
                revision = metadata.revision.0,
                seq = metadata.seq,
                ?transition,
                "task state changed"
            ),
        },
        EventData::OperationStarted(operation) => tracing::debug!(
            monitor_id = %metadata.monitor_id,
            task_id = metadata.task_id.0,
            generation = ?operation.context.generation,
            revision = operation.context.revision.0,
            operation_id = operation.context.operation_id.get(),
            seq = metadata.seq,
            "operation started"
        ),
        EventData::OperationFinished(OperationFinished { context, report }) => tracing::debug!(
            monitor_id = %metadata.monitor_id,
            task_id = metadata.task_id.0,
            generation = ?context.generation,
            revision = context.revision.0,
            operation_id = context.operation_id.get(),
            seq = metadata.seq,
            status = ?report.status(),
            "operation finished"
        ),
        EventData::Preparation(_) => {}
        EventData::TaskRemoved => tracing::info!(
            monitor_id = %metadata.monitor_id,
            task_id = metadata.task_id.0,
            generation = ?metadata.generation,
            revision = metadata.revision.0,
            seq = metadata.seq,
            "task removed"
        ),
        EventData::TaskRegistered(description) => tracing::info!(
            monitor_id = %metadata.monitor_id,
            task_id = metadata.task_id.0,
            generation = ?metadata.generation,
            revision = metadata.revision.0,
            seq = metadata.seq,
            task_name = description.name,
            "task registered"
        ),
        EventData::TaskConfigurationChanged(description) => tracing::info!(
            monitor_id = %metadata.monitor_id,
            task_id = metadata.task_id.0,
            generation = ?metadata.generation,
            revision = metadata.revision.0,
            seq = metadata.seq,
            task_name = description.name,
            "task configuration updated"
        ),
    }
}
