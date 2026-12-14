# sysora-telemetry

Measurement types shared by every Sysora component: timestamps, metrics, labels, series keys and samples.

A `Sample` is one observation of a `Metric` at a `Timestamp`. `Labels` tell apart series of the same metric, for example one per mount point. A `SeriesKey` identifies a series: the metric name plus its labels.

```rust
use sysora_telemetry::{Labels, Metric, Sample, Timestamp, Unit};

const AVAILABLE: Metric = Metric::gauge("fs.avail_bytes", Unit::Bytes);

let at = Timestamp::from_unix_millis(1_700_000_000_000);
let sample = Sample::new(&AVAILABLE, 4096.0, at).labeled(Labels::single("mount", "/var"));

assert_eq!(sample.key().to_string(), r#"fs.avail_bytes{mount="/var"}"#);
```

## Durations

Configuration and command lines write durations as text: `500ms`, `10s`, `1m 30s` or `2d 4h`. `duration::parse` reads that form and `duration::format` writes it, so a value survives a round trip. The units are `ns`, `us`, `ms`, `s`, `m`, `h`, `d` and `w`, numbers are whole, and a number without a unit is an error. `duration::text` plugs the same form into `#[serde(with = "...")]`.

```rust
use std::time::Duration;

use sysora_telemetry::duration;

assert_eq!(duration::parse("1m 30s")?, Duration::from_secs(90));
assert_eq!(duration::format(Duration::from_secs(90)), "1m 30s");
assert!(duration::parse("90").is_err());
# Ok::<(), duration::ParseDurationError>(())
```

## Conventions

- Metric names are dotted, lower case, and end with the unit when it is not a plain count, for example `mem.available_bytes` or `cpu.usage_percent`. There are two exceptions: the pressure averages, such as `pressure.some_avg10` and `cgroup.pressure_full_avg10`, end with their averaging window and have the unit `percent`, and `model.score` has the unit `ratio`.
- Values are `f64`. Counters keep their raw total; rates are separate gauges.
- Labels are bounded by the collectors that create them, so the number of series stays predictable.
- The crate has no dependency besides `serde` and performs no I/O.
