# traffic-engineer-tools Architecture

## `tools-core` modules

`tools-core` is the library for road traffic engineering. Its root groups code by
responsibility. [Module declarations](crates/tools-core/src/lib.rs)

| Module | Responsibility |
|---|---|
| [`monitor`](crates/tools-core/src/monitor/mod.rs) | Runs and manages device scenarios. Owns task configuration, lifecycle, and results. |
| [`polling`](crates/tools-core/src/polling/mod.rs) | Executes an operation with timeouts and retries and reports its attempts. The same mechanism works with any `Pollable` adapter. |
| [`snmp`](crates/tools-core/src/snmp/mod.rs) | Provides an SNMP client, request and value types, and device-specific profiles and OID resolution. |
| [`scn`](crates/tools-core/src/scn.rs) | Converts site identifiers between text and index representations. |
| [`stage`](crates/tools-core/src/stage.rs) | Defines and parses traffic signal stage numbers. |
| [`potok_log`](crates/tools-core/src/potok_log/mod.rs) | Contains scaffolding for parsing Potok SNMP-agent logs. |
| [`error`](crates/tools-core/src/error.rs) | Wraps module-specific errors in the library's common error type. |

The Monitor's scenarios use `polling` and `snmp`. Both expose their own APIs and
work independently of the Monitor. Some domain types cross module boundaries.
SNMP value parsers use `Stage`, and parsing a `Stage` uses `snmp::ParseError`.
[Stage parsing](crates/tools-core/src/stage.rs) ·
[SNMP value parsing](crates/tools-core/src/snmp/parsers/stage_stcip.rs)

## Monitor

The Monitor is an embedded asynchronous service in `tools_core::monitor`. It
helps traffic engineers test and operate traffic controllers and other roadside
network devices by running configurable scenarios and exposing their state and
results. The implemented scenarios send repeated SNMP GET or SET requests.
The CLI hosts the service through `tctl poll`, loads its configuration, and
displays live results. [Monitor API](crates/tools-core/src/monitor/mod.rs) ·
[CLI entry point](crates/tools-cli/src/commands/poll/mod.rs)

`Monitor::new` prepares an empty Monitor with default settings.
`add_initial_task` registers a task synchronously for automatic startup and
returns its ID. `add_initial_tasks` registers a batch and returns its IDs in
input order. `with_ordered_queue_capacity` sets the admission limit for
requests in the shared queue and defaults to 512 messages.
`with_queue_warning_depth` sets the depth above which the orchestrator logs a
backlog warning and defaults to 256 messages. Consumers can subscribe and take
a snapshot before spawning.

`Monitor::spawn` creates the command and report queue and moves the existing
task registry and event channel into the orchestrator. It starts the
orchestrator as a Tokio task, which then starts preparing the initial scenarios.
`RunningMonitor` owns the execution and its shutdown. A cloneable
`MonitorHandle` sends task commands and snapshot requests through the
orchestrator's queue and lets consumers subscribe to events.
[Monitor API](crates/tools-core/src/monitor/runtime/app.rs)

`MonitorHandle::register_task` creates an idle task for a later `start_task`.
`add_and_start_task` registers a task and initiates its preparation in one
command. It publishes registration and the transition to `Preparing` before
returning the task ID. Consumers can subscribe before calling it to observe
startup, then use the same ID to read the task's state or control its execution.

A scenario wraps each operation report in an `Arc` when it creates a
`ScenarioExecution`. The retained result, task history, snapshots, and
`OperationFinished` events share the immutable report. Rust consumers borrow it
through `report()`. Serde serializes the report as the same nested value in the
event and retained result.

Workers enqueue updates and exits synchronously in the same FIFO as commands.
The FIFO accepts worker messages beyond the request admission limit. The
orchestrator applies messages in FIFO order and publishes events to a bounded
broadcast stream without waiting for subscribers. Lagging subscribers can take
a new snapshot and subscribe at its sequence boundary.

Backlog warnings report the monitor ID, queue depth, peak depth, and how long
the current message waited. They appear at the first crossing of the warning
depth in a backlog period. While the depth remains above the threshold, the
orchestrator can log another warning after five seconds. The warning depth
controls diagnostics independently of request admission.

When a request reaches the admission limit, the monitor logs the rejection and
starts shutting down. While the queue remains open,
the monitor rejects new requests, including snapshot reads, with
`MonitorCommandError::QueueFull`. A closed channel or a dropped reply returns
`MonitorCommandError::ChannelClosed`. After the workers exit, the monitor logs
completion and `RunningMonitor::shutdown` returns `MonitorError::QueueFull`.
Both queue errors report the configured capacity. The saturation and completion
logs include the monitor ID and queue capacity.

| Component | Responsibility |
|---|---|
| [Orchestrator](crates/tools-core/src/monitor/runtime/orchestrator/actor.rs) | Owns the task registry and running scenarios. Processes commands and scenario reports through one FIFO with admission control for requests, manages task lifecycles and restarts, and publishes events. |
| [Task model](crates/tools-core/src/monitor/task/mod.rs) | Defines task configuration, lifecycle types, results, metrics, and local history. A configured task selects a scenario. |
| [Scenario execution](crates/tools-core/src/monitor/scenario/mod.rs) | Prepares requests, schedules and performs device operations, and reports progress and results to the orchestrator. |
| [Events](crates/tools-core/src/monitor/event.rs) and [snapshots](crates/tools-core/src/monitor/snapshot.rs) | Give consumers the stream of changes and the current state of the Monitor, respectively. |

```mermaid
flowchart LR
    Host[Host application] -->|commands| Queue[FIFO]
    Queue --> Actor[Orchestrator]
    Actor -->|starts and manages| Scenario[Scenario]
    Scenario -->|updates and exit reports| Queue
    Scenario --> Polling[Polling and retries]
    Polling --> SNMP[SNMP client]
    SNMP <-->|requests and responses| Device[Network device]
    Actor -->|snapshots and events| Host
```
