# Changelog

All notable changes to this project are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The project is
pre-1.0 and in active development: entries summarize user-facing changes, while many
internal refactors are not listed individually.

## [Unreleased]

## [0.4.0] - 2026-12-03

### Added

- `tctl snmp-agent-log` summarizes Potok SNMP agent logs, including SCN counts,
  timestamp ranges, and processing issues with input line numbers. It accepts
  mixed v1 and v2 records and preserves existing annotations.
- `tools-core` exposes `process_snmp_agent_log` for one-pass annotation and
  structured summaries.

### Changed

- `snmp-agent-log` replaces `annotate-potok-log`. It reads `snmp_agent.log` by
  default and saves a dated report with the summary in its header. Use
  `tctl snmp-agent-log input.log -o -` to stream annotated lines to stdout.

## [0.3.0] - 2026-12-02

### Added

- Root `README.md` and per-crate READMEs (`tools-core`, `tctl`, `net-monitor`).
- `CHANGELOG.md`.
- `ScenarioSpec::snmp_get` and `ScenarioSpec::snmp_set` construct scenarios from
  typed SNMP requests, schedules, and attempt settings.
- `MonitorHandle::add_and_start_task` registers a task and starts its preparation
  in one command, then returns the task ID.
- The Swarco SNMP profile supports the `group_state` alias. Exhaustive matches
  on `BusinessValue` must handle the new `GroupStateSwarco` variant.
- `tctl --version` reports the package version.
- Annotated SNMP polling and Potok UG405 stand configuration examples.

### Changed

- `ARCHITECTURE.md` rewritten in English and synced with the current code (scenario
  `impls/` module, mise tasks).
- Public documentation consolidated at the repo root; private notes moved to a gitignored
  `notes/` folder.
- CI build steps now use `--locked` for reproducible builds.
- `Monitor` replaces `Application` as the monitor entry point. `Monitor::new()`
  prepares an empty monitor with defaults. Register startup tasks with
  `add_initial_task` or `add_initial_tasks`, and override the queue capacity with
  `with_ordered_queue_capacity`.
- `MonitorHandle::register_task` replaces `add_task` for registering an idle task.
- Monitor events and retained results share operation reports. In Rust, use
  `report()` to access the report on `OperationFinished` and `ScenarioExecution`.
- `tctl poll` defaults to the compact view and uses UDP port `161` when an SNMP
  GET or SET query omits `port`.
- The compact view shows Potok and Swarco signal groups one per line with the
  raw SNMP response and the source byte of each group.

### Fixed

- The monitor returns `QueueFull` when it rejects commands at the configured
  queue limit. Active scenarios continue running.
- Repeated scenario failures that qualify for restart now stop the task after
  the restart limit is reached.
- `mise run run` now runs the `tctl` binary (`cargo run -p tctl`) instead of failing to
  pick a package.
- Removed the broken `example-traceroute` mise task (missing example) and the unused
  `ENV_FILE` variable from the mise config.

## [0.2.0] - 2026-11-11

### Added
- `tools-core` monitor: a reusable network monitor with typed scenarios (repeating SNMP
  GET/SET), fixed-rate/fixed-delay schedules, orchestrator, restart policy, health and
  execution metrics, snapshots, events, and subscriptions.
- `tools-core` SNMP: device profiles and an OID registry with OID resolution, SET support,
  and parsers for Potok UG405, SWARCO, and STCIP.
- `tools-core` core utilities: SCN conversion (`Scn`), `potok_log` parsing, and coordination
  domain types (`Phase`, `Cycle`, `Epoch`).
- `tctl`: poll dashboard (`classic`/`compact`), `to-scn`/`from-scn` commands, JSONL history
  output, and file logging.
