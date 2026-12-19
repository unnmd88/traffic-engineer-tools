# traffic-engineer-tools Architecture

## `tools-core` modules

`tools-core` is the library for road traffic engineering. Its root groups code by
responsibility. [Module declarations](crates/tools-core/src/lib.rs)

| Module | Responsibility |
|---|---|
| [`monitor`](crates/tools-core/src/monitor/mod.rs) | Runs and manages device scenarios. Owns task configuration, lifecycle, and results. |
| [`polling`](crates/tools-core/src/polling/mod.rs) | Executes an operation with timeouts and retries and reports its attempts. The same mechanism works with any `Pollable` adapter. |
| [`snmp`](crates/tools-core/src/snmp/mod.rs) | Provides standalone SNMP scenarios, an SNMP client, and device profiles for addressing and value codecs. |
| [`snmp2`](crates/tools-core/src/snmp2/mod.rs) | Evaluates the standalone SNMP API with Potok UG405, Peek UG405, Swarco, and Signal SXTP profiles. |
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

Declarative scenarios use `snmp::TargetSpec` for the agent endpoint, profile name,
and optional known SCN. `TargetSpec::with_profile` selects a profile by name,
and `TargetSpec::with_scn` supplies an SCN for offline OID resolution.
An endpoint can be an IP address or hostname and defaults
to port 161. `TargetSpec::from_host` accepts separate host and optional port fields
from callers such as the CLI. Hostname resolution runs during preparation. GET uses a `Community`.
SET and both phase operations use `SnmpWriteAccess`. With omitted
read credentials, `SnmpWriteAccess` uses the write community for associated
reads. An explicitly empty read community is sent as an empty value.

SNMPv2c carries the community as an `OCTET STRING`. The `async-snmp` client
accepts UTF-8 text, and `Community::new` takes that text infallibly and keeps
the original bytes, including whitespace and empty strings. The full SNMP
message size constrains the length, and the agent controls access.
[RFC 1901](https://www.rfc-editor.org/rfc/rfc1901.html#section-3) ·
[RFC 3584](https://www.rfc-editor.org/rfc/rfc3584.html#section-5.3) ·
[Community type](crates/tools-core/src/snmp/community.rs)

`snmp::GetRequest` and `snmp::SetRequest` accept a full `TargetSpec` or a bare
endpoint. Planning validates the request offline and resolves available OIDs
and encodings. Preparation opens the client and can read the SCN. Execution
runs one pass and returns samples for GET or acknowledgement as `Result<(), SnmpError>`
for SET. Each request also offers `run` to call all three stages. A prepared
request exposes the resolved peer address, SCN, and instance OIDs. A prepared
SET exposes its encoded bindings in request order before submission.
[GET request](crates/tools-core/src/snmp/scenario/get.rs) ·
[SET request](crates/tools-core/src/snmp/scenario/set.rs)

`snmp::Operation` is the public catalog of supported scenario kinds and their
parameters. `snmp::ScenarioSpec` combines a target with the selected operation.
GET and SET delegate to the typed request implementations. The
`request_phase` and `phase_cycle` constructors also take a controller profile
name, which takes precedence over any profile on the target. Scenario planning
validates phase numbers and durations. A prepared scenario returns a
`ScenarioOutcome` for each pass. `PreparedScenario::as_set` gives a caller
access to the encoded SET bindings when the scenario was selected at runtime.
All writes, including phase procedure mode changes, happen during execution.
[Scenario inputs](crates/tools-core/src/snmp/scenario/specifications.rs) ·
[Scenario execution](crates/tools-core/src/snmp/scenario/prepare.rs)

`prepare_phase_cycle` and `Operation::PhaseCycle` use the same cycle planner
and preparation code. The resulting cycle runs its timed sequence through
`phase_control`. Scenario preparation and phase control share OID planning in
`addressing`, SCN reads in `site_id`, and client setup in `transport`.
`client` exchanges SNMP varbinds
using explicit instance OIDs. The public SNMP API is available at
`tools_core::snmp`.

GET and SET share the OID planner. Names and aliases use the profile object's
addressing rule. A numeric OID
without an explicit UTC index is used as supplied, including a known base.
An item's optional `utc_index` identifies a numeric UTC base or overrides the
timestamp of a UTC profile object. `UtcIndexSpec::current()` selects index `1`.
`UtcIndexSpec::at_utc(hour, minute, second)` describes a UTC time of day.
Planning validates that time and encodes it as UTC seconds since midnight plus
two. Callers can also supply the decimal MIB index in `1..=86401` directly.
`GetItemSpec::label` overrides the catalog name in the response.
[UTMC Objects Registry, UTCType2TimeStamp](https://img1.wsimg.com/blobby/go/95c7434a-9932-4705-a27f-9ee92d8138be/downloads/UTMC-TS004.006%20Objects%20-%20Main%20Mar10.pdf?ver=1603730512041#page=103)

The `oids` method on each plan shows complete OIDs and any base OIDs and
timestamps still awaiting an SCN. `with_scn` completes those OIDs and dependent
SET encodings offline, including for explicit UTC bases without a profile.
Preparation discovers one SCN when required and supported by the selected
profile. If discovery is unavailable, the caller can supply an SCN before
preparation. For OID resolution alone, `plan_get_items` returns a `GetItemsPlan`
from items, a profile name, and an optional known SCN.
[Scenario module](crates/tools-core/src/snmp/scenario/mod.rs) ·
[OID resolution](crates/tools-core/src/snmp/addressing.rs) ·
[Preparation](crates/tools-core/src/snmp/scenario/prepare.rs)

A SET item can supply a typed SNMP value, text for an explicit SNMP type, or
text for the profile encoder. The first two can be validated independently of
SCN discovery. A profile encoder can depend on the resolved instance OID.
`SnmpInputError` records the affected field or address and the zero-based
position of a request item. A GET or SET scenario requires at least one binding.
The client sends a SET in one packet. Planning rejects more than the client's
10 bindings per SET. The client checks the response count and OID order before
reporting an acknowledgement.

One GET operation can span multiple packets. The client checks that each
requested OID has a response in input order before it returns any results.
GET selects the catalog decoder using the final instance OID, retains the
raw value, and supports a caller-supplied decoder. Decoder
errors are available in the item's `decode_error` alongside the raw value.
Custom value parsers use `ParseError::new` to report a diagnostic.

`monitor::ScheduledScenario::snmp_get` and `snmp_set` bind the corresponding
typed plan to a periodic schedule and attempt policy. `ScheduledScenario::snmp`
also accepts a GET or SET selected through `snmp::ScenarioPlan`. Monitor builds
its task description from the plan's configured inputs and SCN discovery
status. The description omits communities and decoder callbacks.
Each SNMP worker prepares its typed plan with a preparation deadline and reuses
the resulting `PreparedGet` or `PreparedSet` for scheduled attempts. Successful
preparation sends `Built` internally. The orchestrator publishes `ScenarioReady`
for the active generation before publishing the first scheduled operation's
`OperationStarted` event. SNMP agent rejections retain the
numeric status and wire error-index in `SnmpError::Protocol`. Network failures
and timeouts remain distinct so Monitor can retry them. SET opens a separate
client for discovery if it needs reads with a different community.
[Preparation and execution](crates/tools-core/src/snmp/scenario/prepare.rs) ·
[GET example](crates/tools-core/examples/features/snmp_get.rs) ·
[SET example](crates/tools-core/examples/features/snmp_set.rs)

Peek UG405 and Potok UG405 share the OID definitions for `utcReplyGn`,
`utcType2OperationMode`, `utcControlTO`, and `utcControlFn`. GET and SET
preparation applies the same instance rules to these OIDs in both profiles.
Preparation makes at most one discovery exchange for a request with pending
SCN-indexed OIDs. Potok UG405 reads `utcReplySiteID.0`. Peek
UG405 sends `GETNEXT` for the base `utcReplyGn` OID and decodes the index of the
returned instance. One SCN applies to all OIDs the operation builds. An
already formed exact OID is used as supplied, including its index.

The CLI owns the YAML schemas. `tctl scenario` reads one standalone SNMP
specification and calls the public planning, preparation, and execution APIs.
It supports GET, SET, a phase request, and
one timed phase cycle. The CLI applies the `--target` host and optional port
before constructing the spec. The YAML `timeout` sets the timeout per SNMP
exchange. Each GET result starts with the instance OID, followed by the decoded
value when available and the raw SNMP value with its type. Its label and decode
error appear when present.
The CLI uses a monotonic clock to measure planning and preparation together
and execution separately. It prints both durations and their sum after a
successful run.
[Standalone command](crates/tools-cli/src/commands/scenario/execute.rs)

`tctl poll` builds a typed SNMP request for each GET or SET before scheduling
its plan in Monitor. YAML items use `with_scn: true` to request a UTC index for
a numeric base. GET and SET discover a missing SCN when an item requires it.
Set `query.target.scn` to use a known SCN. Flat queries with target fields
directly under `query` use the same addressing rules. SET queries accept the
`community` and `community_r` credential aliases. New Monitor scenario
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

`Operation::RequestPhase` validates one phase against the selected profile.
For Peek UG405 and Potok UG405, preparation resolves the operation mode,
takeover, and force OIDs. Both send the command in one SET with three varbinds. Peek
first checks the mode and verifies entry into monitor mode if starting in
standalone mode. A separate read community can be used for SCN discovery and
Peek operation-mode reads. Swarco sends one SET to the scalar phase command
OID using the existing ITC-2 encoder. The result reports the SNMP
acknowledgement, which can precede the controller's actual phase change.
`Operation::PhaseCycle` uses the same phase procedure for its ordered steps.
One pass waits for each step's duration after acknowledgement, including the
last step, and reports the step position if a phase request fails.
`SnmpPhaseControlSpec` also accepts `TargetSpec` and prepares a reusable
connection for callers that supply phases at runtime.
[Phase control API](crates/tools-core/src/snmp/phase_control.rs) ·
[Phase request example](crates/tools-core/examples/features/snmp_request_phase.rs) ·
[Phase cycle example](crates/tools-core/examples/features/snmp_phase_cycle.rs)

`tctl scan-scn` compares the SCN in `GET utcReplySiteID.0` with the SCN in OIDs
returned by `GETNEXT` from `utcReplySiteID.0` and `utcReplyGn`. It then reads
the distinct `utcReplyGn` instances it found and prints the responses.
[CLI diagnostic](crates/tools-cli/src/commands/scan_scn.rs)

## Standalone SNMP API under evaluation

`tools_core::snmp2` exposes SNMP operations for applications to compose.
Monitor, `tctl poll`, and `tctl scenario` use the existing `snmp` API.
Both modules use `async-snmp` for SNMPv2c and share wire values, MIB OIDs, and
value codecs.

- `objects` defines addresses, object index rules, value syntax, and codecs.
  An `Address` is either a selector variant (`Named`, `NamedUtc`,
  `NamedUtcSite`, `NamedRing`) or a raw variant (`Oid`, `UtcBase`). A selector
  names an object by canonical name/alias or by numeric base OID and is
  resolved in the profile; the raw variants carry a parsed `SnmpOid` and bypass
  the registry. `Named` selects the default instance (`.0` for a scalar, the
  current timestamp for a UTC object). `NamedUtc` pins an explicit timestamp
  and leaves the site pending; `NamedUtcSite` adds an explicit site and
  completes immediately; `NamedRing` inserts a one-based ring number between
  the object's OID prefix and suffix. `UtcBase` appends a UTC index to a
  numeric base. `Object::encode_set_value` uses the named object's custom
  encoder or SNMP syntax; `Object::validate_set_value` checks an already typed
  value. Both check write access and wire compatibility. Numeric addresses can
  use a typed `SnmpValue` or `objects::encode_by_type`.
- `profiles` maps Potok UG405, Peek UG405, Swarco, and Signal SXTP object names
  and aliases to their definitions. `DeviceProfile::discover_scn` uses a
  caller-supplied open client. The internal `site_id` module reads Potok's
  `utcReplySiteID.0` with GET and obtains Peek's SCN from the validated
  `utcReplyGn` instance returned by GETNEXT.
- `plan` owns offline planning. `plan` resolves `(address, label)` pairs into
  `Plan::Ready` or `Plan::NeedsScn`: every item carries a complete instance OID
  (or, while pending, a UTC base awaiting a site), the registry object when the
  profile recognizes it, and its result name (the label, or the object's
  canonical name). `Plan::with_scn` fills missing indices with a known SCN
  offline. `Plan::resolve` discovers the SCN only when needed. Both return
  an already complete plan as is. `Ready::items`
  exposes the validated instance OIDs, objects, and names in input order.
  `PreparedGet` takes a ready plan and the client, stores the transport OIDs
  and decoding context once, and reuses them on each `execute`.
  `PreparedSet::try_new` takes a client and pairs of resolved items and values.
  It enforces the binding count for one PDU, applies each object's access and
  type rules when available, and converts the values to the private transport
  representation once for repeated execution. The client sends a raw `Oid` literally.
  The planner attaches the object when the profile recognizes the instance
  or base.
- `client` provides `Client` for direct exchanges with one agent and community.
  A `Target` accepts `host[:port]` or separate host and port fields. Converting a
  `SocketAddr` to `Target` preserves its port and IPv6 scope ID.
  `Client::connect` delegates address parsing, resolution, and UDP transport
  setup to `async-snmp`. To open another client with a different community for
  the same agent, use the first client's `peer_addr()` as the target.
  `ClientConfig::max_bindings_per_pdu` defaults to 10. GETs can span several
  PDUs. Each SET uses one PDU and must fit within the configured binding limit.
  GET responses must match the requested binding count and OID order. The
  single GETNEXT used for SCN discovery requires exactly one response binding.
  Transport retries default to zero. `ClientConfig::with_retries` enables
  retransmissions after a timeout for each PDU, including SET. A missing SET
  reply can leave the write outcome unknown and trigger a retransmission.
  `SnmpError::Timeout` reports the retry count for the PDU that timed out.

`Address` is plain data: callers build the variants structurally, and the only
text entry point is `Address::parse` (also `FromStr`). It distinguishes names
from literal numeric OIDs. A selector resolves against the profile: a
name/alias is looked up directly, a numeric selector is matched to an object's
base OID. `Named` resolves to the default
instance; `NamedUtc` leaves a pending plan completed by `NeedsScn::with_scn`
or `NeedsScn::resolve`; `NamedUtcSite` and `UtcBase` complete offline. Scalar
names resolve with `.0`. Ring objects require an explicit positive ring number,
which the resolver inserts between the object's OID prefix and suffix. The
Signal SXTP profile also exposes `ring_count` for callers that need the
configured upper bound.

`tctl snmp2-get` exercises the OID API from YAML. It reads a missing SCN on
demand, resolves the plan, and runs a `PreparedGet`. The output uses a
configured label when supplied and the canonical object name otherwise. It
shows raw values and applies any profile decoders.
[Experimental GET command](crates/tools-cli/src/commands/snmp2_get.rs)

[Offline OID example](crates/tools-core/examples/building_blocks/snmp2_oid.rs) ·
[GET and SET example](crates/tools-core/examples/features/snmp2_requests.rs)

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
results. `ScenarioKind::ALL` lists the built-in catalog entries. It contains
periodic SNMP GET and SET. `ScheduledScenario::kind` and
`ScenarioDescription::kind` identify the entry used by a task. A
`ScheduledScenario` holds validated parameters for the selected implementation,
and `TaskConfig` assigns it to a task.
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
| [Orchestrator](crates/tools-core/src/monitor/runtime/orchestrator/actor.rs) | Owns the task registry. Processes commands and scenario reports through one FIFO with admission control for requests, spawns workers and timers, publishes events, and replies to commands. |
| [Task lifecycle](crates/tools-core/src/monitor/runtime/orchestrator/entry.rs) | Applies commands and reports for one task, checks worker generations, and decides when to restart. Its internal state distinguishes a paused live worker from a paused task that needs a new worker on resume. |
| [Task model](crates/tools-core/src/monitor/task/mod.rs) | Defines task configuration, lifecycle types, results, metrics, and local history. A configured task selects a scenario. |
| [Scenario catalog](crates/tools-core/src/monitor/scenario/spec.rs) | Lists supported kinds and holds the validated configuration of the selected implementation. |
| [Scenario execution](crates/tools-core/src/monitor/scenario/runtime.rs) | Dispatches the selected scenario and supervises its cancellation. The SNMP implementation prepares requests, schedules attempts and operations, and reports progress and results. |
| [Events](crates/tools-core/src/monitor/event.rs) and [snapshots](crates/tools-core/src/monitor/snapshot.rs) | Give consumers the stream of changes and the current state of the Monitor, respectively. |

```mermaid
flowchart LR
    Host[Host application] -->|commands| Queue[FIFO]
    Queue --> Actor[Orchestrator]
    Actor -->|starts and manages| Scenario[Selected scenario]
    Scenario -->|updates and exit reports| Queue
    Scenario --> Polling[Polling and retries]
    Polling --> SNMP[SNMP client]
    SNMP <-->|requests and responses| Device[Network device]
    Actor -->|snapshots and events| Host
```
