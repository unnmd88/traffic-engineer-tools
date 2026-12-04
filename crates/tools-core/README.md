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

### Direct SNMP requests

The [SNMP module guide](mod@crate::snmp) shows how to describe, prepare, and execute a GET
or SET. The same prepared request can be executed repeatedly.

### Potok SNMP agent logs

Use `potok_log::process_snmp_agent_log` to annotate a log and collect SCN counts,
the timestamp range, and processing issues in one pass.

The example reads an original Potok v1 or v2 log and writes the annotated log
to standard output. [Example source](examples/potok_log.rs)

```bash
cargo run -p tools-core --example potok_log -- input.log > annotated.log
```

### Monitor

```rust
use tools_core::monitor::Monitor;

let monitor = Monitor::new();
let subscription = monitor.subscribe_with_snapshot();
assert!(subscription.snapshot.tasks.is_empty());
```

Use `add_initial_task` to register one task and obtain its ID. Use
`add_initial_tasks` to register a list of `(TaskConfig, RunLimit)` pairs and
obtain the IDs in input order. Call `spawn` from a Tokio runtime to start the
monitor and its initial tasks. See the full [async launch example](examples/monitor.rs).

On a running monitor, `handle.register_task(config).await?` registers an idle
task for a later `start_task`. Call `handle.add_and_start_task(config, limit).await?`
to register and start preparation in one command. It returns the task ID while
the scenario prepares in the background. Subscribe first to observe startup events.
