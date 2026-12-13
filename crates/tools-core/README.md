# tools-core

Library for road-traffic management (ОДД) tasks.

## Ready-made features

- [`scn`] — SCN conversion (ASCII ↔ dotted ↔ scn-index ↔ utc-index);
- [`snmp`] — direct SNMP GET and SET requests.
- [`monitor`] — polling and controlling traffic controllers via scenarios.
- [`potok_log`] — Potok SNMP agent log annotation and summaries.

## Usage

### SCN conversion

```rust
use tools_core::Scn;

let s = Scn::from_str("ABC").unwrap();
assert_eq!(s.to_dotted(), "65.66.67");
assert_eq!(s.to_utc_index(), ".1.3.65.66.67");

let parsed = Scn::from_utc_index(".1.3.65.66.67").unwrap();
assert_eq!(parsed, s);
```

Run the conversion example to print the SCN in all supported formats, including
the UTC index to append to an OID in a MIB browser. [Example source](examples/features/scn.rs)

```bash
cargo run -p tools-core --example scn -- str CO101
```

### SNMP scenarios

Use [`GetRequest`](crate::snmp::GetRequest) to read samples and
[`SetRequest`](crate::snmp::SetRequest) to write bindings. Call `plan` to validate
the request offline, `with_scn` if you supply an SCN after planning, `prepare`
to open the transport, and `execute` to run the operation. For one-shot calls,
each request also has a `run` method.

Use [`ScenarioSpec`](crate::snmp::ScenarioSpec) and [`run`](crate::snmp::run)
when the operation is selected at runtime. The scenario API covers GET, SET,
phase requests, and phase cycles.
See the [SNMP module guide](mod@crate::snmp) for complete examples.

- **GET** reads the current stage from a Potok UG405 test agent at `127.0.0.1:1162`
  with community `public`. Preparation discovers the SCN and resolves the indexed
  OID. [GET example source](examples/features/snmp_get.rs)
- **SET** writes `Traffic lab` to `sysContact.0` on a writable SNMPv2c test agent
  at `127.0.0.1:1163` with community `private`. [SET example source](examples/features/snmp_set.rs)
- **Request phase** sends a phase command using the controller's profile and
  reports its acknowledgement. [Phase request example](examples/features/snmp_request_phase.rs)
- **Phase cycle** runs one pass through a timed sequence of phase requests.
  [Phase cycle example](examples/features/snmp_phase_cycle.rs)

```bash
cargo run -p tools-core --example snmp_get
cargo run -p tools-core --example snmp_set
```

### Potok SNMP agent logs

Use `potok_log::process_snmp_agent_log` to annotate a log and collect SCN counts,
the timestamp range, and processing issues in one pass.

The example reads an original Potok v1 or v2 log and writes the annotated log
to standard output. [Example source](examples/features/potok_log.rs)

```bash
cargo run -p tools-core --example potok_log -- input.log > annotated.log
```

### Monitor

Pass a [`GetPlan`](crate::snmp::GetPlan) to
[`ScheduledScenario::snmp_get`](crate::monitor::ScheduledScenario::snmp_get) or a
[`SetPlan`](crate::snmp::SetPlan) to
[`ScheduledScenario::snmp_set`](crate::monitor::ScheduledScenario::snmp_set)
with a schedule and attempt policy, then supply the scenario to `TaskConfig`.
[`ScheduledScenario::snmp`](crate::monitor::ScheduledScenario::snmp) accepts a
GET or SET plan selected at runtime.

```rust
use tools_core::monitor::Monitor;

let monitor = Monitor::new();
let subscription = monitor.subscribe_with_snapshot();
assert!(subscription.snapshot.tasks.is_empty());
```

Use `add_initial_task` to register one task and obtain its ID. Use
`add_initial_tasks` to register a list of `(TaskConfig, RunLimit)` pairs and
obtain the IDs in input order. Call `spawn` from a Tokio runtime to start the
monitor and its initial tasks. The example runs a repeating GET against a local
SNMP agent on port 161. [Example source](examples/features/monitor.rs)

```bash
cargo run -p tools-core --example monitor
```

On a running monitor, `handle.register_task(config).await?` registers an idle
task for a later `start_task`. Call `handle.add_and_start_task(config, limit).await?`
to register and start preparation in one command. It returns the task ID while
the scenario prepares in the background. Subscribe first to observe startup events.
