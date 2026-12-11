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

## Conventions

- Metric names are dotted, lower case, and end with the unit when it is not a plain count, for example `mem.available_bytes` or `cpu.usage_percent`.
- Values are `f64`. Counters keep their raw total; rates are separate gauges.
- Labels are bounded by the collectors that create them, so the number of series stays predictable.
- The crate has no dependency besides `serde` and performs no I/O.
