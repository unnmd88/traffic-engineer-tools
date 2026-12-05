//! Canonical consumer example for the Monitor.
//!
//! Shows the full lifecycle from a consumer's point of view:
//! build a task, subscribe before start, spawn, read events, take a snapshot, shut down.

use std::{num::NonZeroU64, time::Duration};

use tools_core::{
    monitor::{EventData, Monitor, PollSchedule, RunLimit, ScenarioSpec, TaskConfig, TaskStatus},
    polling::AttemptConfig,
    snmp::{RawSnmpOidItem, SnmpGetSpec},
};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // 1. Describe one task: a repeating SNMP GET of a single OID.
    let request = SnmpGetSpec::from_raw(
        "127.0.0.1".to_string(),
        161,
        "public".to_string(),
        None,
        vec![RawSnmpOidItem {
            name: Some("sysDescr".to_string()),
            oid: "1.3.6.1.2.1.1.1.0".to_string(),
            addressing: Default::default(),
        }],
    )?;
    let scenario = ScenarioSpec::snmp_get(
        request,
        PollSchedule::fixed_delay(Duration::from_secs(1))?,
        AttemptConfig::try_new(Duration::from_millis(500), 2, Duration::from_millis(100))?,
    )?;
    let task = TaskConfig::try_new("sysDescr".to_string(), scenario, 3)?;

    // 2. Register the task and subscribe before starting to observe startup events.
    let mut monitor = Monitor::new();
    let task_id = monitor.add_initial_task(task, RunLimit::Runs(NonZeroU64::new(3).unwrap()));
    let mut sub = monitor.subscribe_with_snapshot();
    println!("snapshot before start: {} task(s)", sub.snapshot.tasks.len());

    // 3. Start and take a handle for commands and snapshots.
    let running = monitor.spawn();
    let handle = running.handle();

    // 4. Read events until the task completes or fails.
    while let Ok(event) = sub.events.recv().await {
        match &event.data {
            EventData::OperationStarted(operation) => {
                println!(
                    "operation {} started: {}",
                    operation.context.operation_id.get(),
                    operation.purpose
                );
            }
            EventData::OperationFinished(operation) => {
                let report = operation.report();
                println!(
                    "operation {} finished: {:?}, {} ms, at {}",
                    operation.context.operation_id.get(),
                    report.status(),
                    report.elapsed.as_millis(),
                    report.finished_at,
                );
            }
            data => println!("seq {}: {data:?}", event.metadata.seq),
        }
        if event.metadata.task_id == task_id
            && matches!(event.data, EventData::TaskStateChanged(ref transition)
                if matches!(transition.current, TaskStatus::Completed | TaskStatus::Failed))
        {
            break;
        }
    }

    // 5. Final snapshot: status and result of the task.
    let snapshot = handle.get_snapshot().await?;
    for view in &snapshot.tasks {
        println!(
            "task '{}': status={:?}, result_context={:?}",
            view.configuration.description.name,
            view.status,
            view.result.as_ref().map(|result| result.context)
        );
    }

    // 6. Graceful shutdown waits for the orchestrator, scenarios, and timers.
    running.shutdown().await?;
    Ok(())
}
