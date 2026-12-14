# sysora-event-engine

Bounded in-memory storage for samples, with the windows and statistics that detectors and models need.

- `RingBuffer` keeps the newest items and counts what it had to drop.
- `Series` is a ring buffer of points that rejects non-finite values and timestamps up to one second older than its newest point (`CLOCK_STEP_TOLERANCE`). A larger step back is accepted and interrupts the series with the reason `ClockStep`.
- `Window` is a snapshot of a series with `mean`, `std_dev`, `median`, `mad`, `min`, `max` and a least-squares `trend`.
- `SeriesStore` indexes series by `SeriesKey`, caps the number of series, and evicts series that stopped reporting.

```rust
use sysora_event_engine::{SeriesStore, StoreLimits};
use sysora_telemetry::{Metric, Sample, SeriesKey, Timestamp, Unit};

const AVAILABLE: Metric = Metric::gauge("mem.available_bytes", Unit::Bytes);

let mut store = SeriesStore::new(StoreLimits::default());
for step in 0..10_u32 {
    let at = Timestamp::from_unix_millis(u64::from(step) * 10_000);
    let value = 1_000_000.0 - 50_000.0 * f64::from(step);
    store.ingest(&[Sample::new(&AVAILABLE, value, at)]);
}

let series = store.get(&SeriesKey::bare("mem.available_bytes")).unwrap();
let trend = series.window_last(10).trend().unwrap();
let seconds_left = trend.seconds_until(0.0).unwrap();

assert!(trend.slope_per_second < 0.0);
assert!((seconds_left - 110.0).abs() < 1.0);
```

## Limits

Memory is bounded by `capacity_per_series * max_series` points. A sample for a new series is rejected once `max_series` is reached, and the rejection is counted, so a runaway label set shows up in the totals instead of in the process size.
