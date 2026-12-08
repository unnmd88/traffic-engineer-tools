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
- `with_scn: true` appends an SCN index to a numeric base using the profile.
  The base can be outside the catalog.

Use `query.target.scn` to supply a known SCN. GET discovers a missing SCN
when an item requires it. For GET, omit the former `discover_scn` setting.
Replace `discover_scn: false` with `scn` if you want to supply a known SCN.
For SET, enable discovery with `query.target.discover_scn: true`.
The profile decoder for the final instance is used when available. Set
`raw_value: true` on a GET item for the raw SNMP value.

For SET, set `value_type` to encode the supplied text as an explicit SNMP type.
Omit it to use the profile encoder for the final instance OID. For a numeric
base without `with_scn`, supply `value_type` or address the object by name so
the profile can build the instance.

Existing flat queries can put `host`, `port`, `profile`, and `scn` directly
under `query`. This form uses profile rules for known numeric bases and
discovers the SCN when required and no SCN was supplied. It supports the
per-item `addressing` values `profile`, `exact`, and `with_scn`. For SET,
`community` and `community_r` are accepted as aliases for the write and read
communities.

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
