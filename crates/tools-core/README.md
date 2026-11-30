# tools-core

Library for road-traffic management (ОДД) tasks.

## Ready-made features

- [`scn`] — SCN conversion (ASCII ↔ dotted ↔ scn-index ↔ utc-index);
- [`monitor`] — polling and controlling traffic controllers via scenarios.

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
