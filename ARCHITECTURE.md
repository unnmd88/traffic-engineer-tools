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
| [`potok_log`](crates/tools-core/src/potok_log/mod.rs) | Annotates Potok SNMP agent logs with UG405 stage information. |
| [`error`](crates/tools-core/src/error.rs) | Wraps module-specific errors in the library's common error type. |

The Monitor's scenarios use `polling` and `snmp`. Both expose their own APIs and
work independently of the Monitor. Some domain types cross module boundaries.
SNMP value parsers use `Stage`, and parsing a `Stage` uses `snmp::ParseError`.
[Stage parsing](crates/tools-core/src/stage.rs) ·
[SNMP value parsing](crates/tools-core/src/snmp/parsers/stage_stcip.rs)

The Swarco and Potok UG405 profiles expose `group_state` for SNMP GET. The
profile's parser decodes one byte per signal group using the vendor's state
table. Swarco entries expose a one-based position in the response and the
original byte, from which the typed state is derived.
Their text representation includes a color prefix when the MIB state names a
color, for example `GREEN restGreen`.
[OID definitions](crates/tools-core/src/snmp/registry/device_profiles/profiles.rs) ·
[Swarco group states](crates/tools-core/src/snmp/group_state_swarco.rs)

GET, SET, and phase control share `SnmpTarget`, which holds a socket address,
an optional reference to a `DeviceProfile` entry, and an optional SCN source.
`SnmpTargetInput` resolves the configured profile name during validation. Rust
callers can also use `DeviceProfile::by_name` and `SnmpTarget::with_profile`.
GET uses a `Community`, and SET and phase control use `SnmpWriteAccess`. With omitted
read credentials, `SnmpWriteAccess` uses the write community for associated
reads. An explicitly empty read community is sent as an empty value.

SNMPv2c carries the community as an `OCTET STRING`. The `async-snmp` client
accepts UTF-8 text, and `Community::new` takes that text infallibly and keeps
the original bytes, including whitespace and empty strings. The full SNMP
message size constrains the length, and the agent controls access.
[RFC 1901](https://www.rfc-editor.org/rfc/rfc1901.html#section-3) ·
[RFC 3584](https://www.rfc-editor.org/rfc/rfc3584.html#section-5.3) ·
[Community type](crates/tools-core/src/snmp/community.rs)

An `OidTarget` selects an exact numeric OID, profile-based addressing, or a
numeric base that needs the profile's SCN index. Names and aliases use the
instance rule of the catalog object. Profile-based addressing also applies
that rule to known numeric bases. An exact numeric OID is sent as supplied,
including a known base. Explicit SCN indexing requires a profile with an SCN
rule and accepts bases outside the catalog. A known instance or a base with
another index rule is rejected.

`SnmpGetRequest::try_new` and `SnmpSetRequest::try_new` validate the target
and items without opening a socket. Target validation parses
the host, port, profile, and SCN, and defaults an omitted port to 161.
`SnmpOidInput` accepts a numeric OID or profile name and provides an explicit
SCN-indexed base. A SET value can be supplied as a typed value, as text for
an explicit SNMP type, or as text for the profile encoder. A known SCN is
bound during validation. An SCN obtained from the device is bound during
preparation. Both paths build the index directly from the SCN bytes and
validate the complete instance OID. `SnmpInputError` distinguishes a target
field, an OID, and a SET value. It records the field or address and, for
request items, the zero-based position. Preparation returns input errors
through `SnmpError::Input` when they depend on a discovered SCN.
[Target and access](crates/tools-core/src/snmp/target.rs) ·
[Request validation](crates/tools-core/src/snmp/request.rs) ·
[OID resolution](crates/tools-core/src/snmp/resolve.rs)

Applications call `snmp::prepare_get` or `snmp::prepare_set` with a
validated request. The resulting `PreparedGet`
or `PreparedSet` owns the client and instance OIDs for repeated `execute()`
calls. Preparation selects the GET decoder from the profile using the final
instance OID. Catalog entries can have an exact instance rule or an indexed
pattern, and their MIB names and aliases are optional. GET retains the raw
SNMP value. Callers can request raw values only or supply a Rust parser.
A parser failure is available in the item's `decode_error` alongside the raw
value, and the GET exchange remains successful. Custom value parsers use
`ParseError::new` to report a diagnostic.

Monitor scenario specs contain validated requests. Monitor uses the same
preparation and execution, applies one deadline to preparation, and reports
its lifecycle through task state changes. SNMP agent rejections retain the
numeric status and wire error-index in `SnmpError::Protocol`. Network failures
and timeouts remain distinct so Monitor can retry them. SET opens a separate
client for discovery if it needs reads with a different community.
[Preparation](crates/tools-core/src/snmp/prepare.rs) ·
[Execution](crates/tools-core/src/snmp/prepared.rs) ·
[GET example](crates/tools-core/examples/features/snmp_get.rs) ·
[SET example](crates/tools-core/examples/features/snmp_set.rs)

Peek UG405 and Potok UG405 share the OID definitions for `utcReplyGn`,
`utcType2OperationMode`, `utcControlTO`, and `utcControlFn`. GET and SET
preparation applies the same instance rules to these OIDs in both profiles.
With discovery selected, preparation makes at most one discovery exchange
and only when an OID needs an SCN. Potok UG405 reads `utcReplySiteID.0`. Peek
UG405 sends `GETNEXT` for the base `utcReplyGn` OID and decodes the index of the
returned instance. One SCN applies to all OIDs the operation builds. An
already formed exact OID is used as supplied, including its index.

The CLI owns the YAML schema and forwards SNMP parameters to the library's
request constructors. The target selects a known SCN with `query.target.scn`
or enables discovery with `query.target.discover_scn`. YAML items use
`with_scn: true` to request SCN indexing for a numeric base.
For flat queries with target fields directly under `query`, the CLI selects
profile-based addressing and SCN discovery by default. Flat SET queries
accept the `community` and `community_r` credential names. New Monitor scenario
descriptions, including events written to history, use the canonical profile
name from the registry. Older descriptions with names such as `PotokUg405`
retain their original spelling when read.
[Profile lookup](crates/tools-core/src/snmp/registry/device_profiles/model.rs) ·
[SCN discovery](crates/tools-core/src/snmp/site_id.rs)

The device profile registry defines the canonical names, address rules, aliases, value syntax, read parsers,
and write encoders for GET and SET. Phase control resolves its command OIDs
from the same object definitions. The Signal SXTP catalog includes the
interface module version and the current phase inside a ring. The ring
number occupies one arc between fixed portions of the instance OID.
[Device profiles](crates/tools-core/src/snmp/registry/device_profiles/profiles.rs)

Applications can send a phase command with `snmp::prepare_phase_control` and
`PreparedPhaseControl::request_phase`. For Peek UG405 and Potok UG405,
preparation uses the selected SCN source and resolves the operation mode,
takeover, and force OIDs. Both send the command in one SET with three varbinds. Peek
first checks the mode and verifies entry into monitor mode if starting in
standalone mode. A separate read community can be used for SCN discovery and
Peek operation-mode reads. Swarco sends one SET to the scalar phase command
OID using the existing ITC-2 encoder. The result reports the SNMP
acknowledgement, which can precede the controller's actual phase change.
[Phase control API](crates/tools-core/src/snmp/phase_control.rs) ·
[Phase request example](crates/tools-core/examples/features/snmp_request_phase.rs)

`tctl scan-scn` compares the SCN in `GET utcReplySiteID.0` with the SCN in OIDs
returned by `GETNEXT` from `utcReplySiteID.0` and `utcReplyGn`. It then reads
the distinct `utcReplyGn` instances it found and prints the responses.
[CLI diagnostic](crates/tools-cli/src/commands/scan_scn.rs)

## Potok SNMP agent logs

`potok_log::process_snmp_agent_log` streams a reader into a writer and returns
a typed summary. For `SET utcControlFn` records it decodes the SCN with
`Scn::from_utc_index` and
passes the raw octets after the OID to the shared UG405 bitmask parser in
both formats. A ` | ` separator follows the original record. The annotation
contains the generated `hexstr:` for v1, the decimal `stage:`, and the quoted
`scn:`. For each SCN the processor tracks `since_prev_set:` and
`since_prev_change:` in seconds with millisecond precision. A repeated SET
updates the command timestamp. The first decoded stage establishes the
baseline, and every subsequent change in decoded stage updates the change
timestamp after computing that record's intervals. Each interval uses input
order and is omitted when a timestamp is unavailable or the difference is
negative. For v2 the processor compares the mask with `hexstr:` byte for byte.
A mismatch appends `error:` to the line and processing continues. The summary includes
line and stage record counts, SCN counts, the earliest and latest recognized
timestamps, and issues with their input line numbers. Processing preserves
original bytes, line endings, and existing annotations. Malformed records
are recorded in the summary and copied as received. The annotation-only
`annotate_snmp_agent_log` API retains fail-fast handling of malformed records.

`tctl snmp-agent-log` defaults to reading `snmp_agent.log` and saving a dated
report with the summary at the top. It stages the annotated body, then
publishes the finished report without overwriting an existing file. The
versioned header identifies reports that should be rejected on input.
`-` selects stdin and `-o -` streams the annotated body to stdout. The CLI
prints the summary and destination to stderr.
[Log processor](crates/tools-core/src/potok_log/snmp_agent.rs) ·
[Library example](crates/tools-core/examples/features/potok_log.rs) ·
[CLI command](crates/tools-cli/src/commands/potok_log.rs)

## Monitor

The Monitor is an embedded asynchronous service in `tools_core::monitor`. It
helps traffic engineers test and operate traffic controllers and other roadside
network devices by running configurable scenarios and exposing their state and
results. The implemented scenarios send repeated SNMP GET or SET requests.
The CLI hosts the service through `tctl poll`, loads its configuration, and
displays live results. The `tctl --version` option reports the CLI package
version. [Monitor API](crates/tools-core/src/monitor/mod.rs) ·
[CLI entry point](crates/tools-cli/src/commands/poll/mod.rs)

The SNMP request constructors supply port `161` when `query.target.port`
is omitted.

The CLI defaults to the compact view. It displays the raw SNMP value followed
by one line per Potok or Swarco signal group. Each group line ends with its
original byte in hex.
Potok rows show the full main and arrow signal names, such as `RED-YELLOW/GREEN`.

`Monitor::new` prepares an empty Monitor with default settings.
`add_initial_task` registers a task synchronously for automatic startup and
returns its ID. `add_initial_tasks` registers a batch and returns its IDs in
input order. `with_ordered_queue_capacity` sets the admission limit for
requests in the shared queue and defaults to 512 messages.
Consumers can subscribe and take a snapshot before spawning.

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

The orchestrator uses exponential backoff for failures before a scenario
reports `Built`. A successful preparation resets that backoff. After `Built`,
a fatal execution error or a caught panic counts toward a separate threshold.
The first two failures allow a restart after one second. The third leaves the
task in `Failed` with its cause in the transition and snapshot. An automatic
restart preserves the remaining run limit. Three accounted operations in a
single generation restore the execution recovery budget. A new task start
resets both failure counters. A pause preserves the execution failure count
and defers any eligible restart until the task is resumed.

A host can read the instantaneous admission count with
`MonitorHandle::queue_depth()` without enqueueing a request. The count includes
messages being enqueued and can exceed the admission limit through worker
reports. Backlog warnings report the monitor ID, queue depth, peak depth, and
how long the current message waited. The orchestrator uses an internal warning
threshold of 256 messages and can repeat a warning after five seconds while the
depth remains above it.

At or above the admission limit, external requests, including snapshot reads,
return `MonitorCommandError::QueueFull` before enqueueing. Each rejection logs
a warning with the monitor ID, queue depth, and configured limit. The
orchestrator continues processing accepted requests and worker reports, and
external requests can be retried once the depth falls below the limit.
`RunningMonitor::shutdown` enqueues its shutdown command independently of the
admission limit. A closed channel or a dropped reply returns
`MonitorCommandError::ChannelClosed`.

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
