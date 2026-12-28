# sysora-evidence

Read-only evidence tools for the Sysora harness. Each tool is a `sysora_tool::Tool`
that reads what the agent already wrote to disk and returns bounded, typed
summaries. None of them writes, executes or opens a network connection.

| Tool | Risk | Needs | Returns |
| --- | --- | --- | --- |
| `status.read` | `read` | `status.read` | version, running, liveness (`alive`, `stale`, `stopped`), ticks, time of the last write, count of open incidents |
| `incidents.list` | `read` | `status.read` | the newest incidents (at most 50) with id, domain, severity, peak severity, opened time, resolved flag and member count; the text of the findings is left out |
| `evidence.series` | `read` | `series.read` scoped to the metric name | count, first and last time, minimum, maximum, mean and last value of the newest values of one metric in the recorded trace |

`evidence.series` is registered only when a trace path is given.

## Bounds

- `status.read` answers within 1 KiB and 5 s; `incidents.list` within 16 KiB and 5 s.
- `evidence.series` keeps at most 1000 values (default 60), reads at most 2,000,000 rounds of the trace and answers within 2 KiB and 30 s. When the scan reaches the round limit the answer says `scan_limited: true`; a trace that ends in a torn line says `trace_truncated: true`.
- Every call checks the cancel token between rounds of the trace.

## What the tools do not do

- Failures never echo file content: a damaged status file or trace gives a fixed message.
- `evidence.series` merges every label set of the metric and reports how many it saw (`label_sets`); it does not select one.
- Non-finite values are left out.
- There is no tool that reads a stored case; the cases of the agent are not part of this crate.

## Use

```rust
use sysora_evidence::register_all;
use sysora_tool::Registry;

let registry = Registry::new();
register_all(&registry, None, "/var/lib/sysora/status.json".into())?;
assert_eq!(registry.names(), ["incidents.list", "status.read"]);
# Ok::<(), sysora_tool::RegistryError>(())
```

Which calls actually run is decided by `sysora-policy` and the grant of the call, not by this crate.
