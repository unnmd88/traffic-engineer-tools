# tctl

CLI for `tools-core`: a real-time network monitor and other ready-to-use cases.

## Build

```sh
cargo build -p tctl
```

The binary is produced at `target/debug/tctl`. You can also run it without an explicit
build step:

```sh
cargo run -p tctl -- <command>
```

Run `tctl --version` to check the version of the binary.

## Commands

### `scenario` — execute one scenario

`tctl scenario` reads a YAML file, executes one pass, and prints the outcome.
See the [example configuration](examples/scenario.yaml) for a GET of
`sysDescr.0`.

```sh
tctl scenario --config examples/scenario.yaml
tctl scenario --config examples/scenario.yaml --target 127.0.0.1:1162
```

Set `timeout` at the root of the file to limit each SNMP exchange, including SCN
discovery. Values such as `500ms` and `2s` are accepted. Omitting it uses the SNMP
transport default. Exchanges are attempted once.

`--target HOST[:PORT]` overrides the host and any explicit port. A host-only
override keeps the configured port, which defaults to 161. Use brackets around
an IPv6 address with a port. The file may omit `target.host` when the flag
supplies it. The configured profile and SCN apply to the selected endpoint.

The `scenario.query_type` field selects the operation.

| Value | Operation fields |
|---|---|
| `snmpget` | `community` and `oids`. An item accepts `oid`, optional `name`, `with_scn`, and `raw_value`. |
| `snmpset` | `write_community` and `oids`. Each item takes `oid` and a quoted `value`, with optional `name`, `value_type`, and `with_scn`. |
| `snmp_request_phase` | `write_community`, `target.profile`, and a numeric `stage`. |
| `snmp_phase_cycle` | `write_community`, `target.profile`, and a list of `steps` with a numeric `stage` and a `duration` such as `5s`. |

SET and both phase operations accept a separate `read_community` for associated
reads. A phase step's duration starts at acknowledgement. Errors return a
nonzero exit code.

GET prints the instance OID, the decoded value when available, and the raw value
with its SNMP type. The label and any decode error follow when present. The
label comes from the item's `name` or the profile's MIB name. Set
`raw_value: true` to skip decoding for an item.

After a successful run, `Metrics` reports preparation, execution, and total time
in milliseconds. Preparation includes validation, transport setup, and SCN
discovery when required. Execution includes the configured waits in a phase
cycle.

### `snmp2-get` — try the experimental GET API

```sh
tctl snmp2-get --config examples/snmp2-get.yaml
```

The [example configuration](examples/snmp2-get.yaml) reads the operating mode
and current stage from a local Potok UG405 agent at `127.0.0.1:1162`.
An `oid` can be a numeric instance OID or an object name from the selected
`profile`. A named UTC object defaults to its current value. Set `utc_time`
on an item for an explicit time since UTC midnight, such as `1h`. On a
numeric OID, `utc_time` treats the number as a base for a UTC/SCN index.

Set `scn` to supply a known SCN. When an OID needs an SCN and the file omits
it, the command can read it from a Potok UG405 or Peek agent. It prints the
instance OIDs, raw values, and any decoded values. Set `label` on an item to
choose its display name.

### `poll` — run the monitor

Polls devices according to a YAML configuration of tasks.

```sh
tctl poll --config examples/poll.yaml
tctl poll --config examples/poll.yaml --view classic
```

`--view` selects either the `compact` dashboard (default) or `classic`.

Each task is a repeating query (e.g. an SNMP GET) with an interval, attempt policy, and
target. The `query.target.port` field accepts an integer in `1..=65535` and
defaults to UDP port `161` for SNMP GET and SET.
A `history_sink` path lets the CLI record monitor events as JSONL. If its writer
lags behind the event stream, polling continues and the CLI reports an incomplete journal
when it exits. The optional root setting `ordered_queue_capacity` sets the queue
depth at which the monitor rejects external requests with `QueueFull`. It
defaults to 512 messages. Polling continues, and the dashboard retries snapshot
requests as space becomes available. The monitor logs backlog warnings. See
[`examples/poll.yaml`](examples/poll.yaml) for a minimal configuration.

Set the IP address and optional profile under `query.target`. A GET takes
`query.community`. A SET takes `query.write_community` and an optional
`query.read_community` for SCN discovery.

- An object name or alias uses the profile to build its instance OID.
- A numeric OID is sent as written. Include `.0` for a scalar instance.
- `with_scn: true` appends a UTC index using the SCN. The numeric base can
  be outside the profile catalog.

Use `query.target.scn` to supply a known SCN. GET and SET discover a missing
SCN using the selected profile when an item requires it.
The profile decoder for the final instance is used when available. Set
`raw_value: true` on a GET item for the raw SNMP value.

For SET, set `value_type` to encode the supplied text as an explicit SNMP type.
Omit it to use the profile encoder for the final instance OID. For a numeric
base without `with_scn`, supply `value_type` or address the object by name so
the profile can build the instance.

Existing flat queries can put `host`, `port`, `profile`, and `scn` directly
under `query` with the same addressing rules. For SET, `community` and
`community_r` are accepted as aliases for the write and read communities.

### `to-scn` / `from-scn` — SCN conversion

`to-scn` converts an ASCII Site Control Number (SCN) to its SNMP UTC table
index. `from-scn` decodes that index back to the SCN.

```sh
tctl to-scn CO101
tctl from-scn .1.5.67.79.49.48.49
tctl to-scn CO101 --output json
```

The index has the form `.1.<length>.<decimal ASCII codes>`. In the example,
`CO101` has five characters, so the length component is `5`.

Both commands print the SCN and its index. The default `--output human` uses
the labels `scn` and `utc`. The `json` and `pretty-json` formats use the keys
`scn` and `index`.

### `snmp-agent-log` — annotate a Potok SNMP agent log

```sh
tctl snmp-agent-log
tctl snmp-agent-log input.log -o report.log
tctl snmp-agent-log - -o - < input.log > annotated.log
```

By default the command reads `snmp_agent.log` in the current directory and
creates `processed_snmp_log_<date>_<time>.log` with a summary at the top. Use
`-o <path>` to name the report. An existing output path is preserved. Use
`-o -` to stream annotated lines to stdout. The command prints the summary
and output destination to stderr. Logs can contain a mix of v1 and v2
records. A versioned report header identifies a file that has already been
processed. Stage annotations show `since_prev_set:` and `since_prev_change:`
in seconds for the same SCN when the respective intervals are available.

## License

MIT — see the [workspace license](../../LICENSE).
