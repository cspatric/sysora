# sysora-event-engine

Bounded in-memory storage for samples, with the windows and statistics that detectors and models need.

- `RingBuffer` keeps the newest items and counts what it had to drop.
- `Series` is a ring buffer of points that rejects non-finite values and timestamps up to one second older than its newest point (`CLOCK_STEP_TOLERANCE`). A larger step back is accepted and interrupts the series with the reason `ClockStep`.
- `Window` is a snapshot of a series with `mean`, `std_dev`, `median`, `mad`, `min`, `max` and a least-squares `trend`.
- `SeriesStore` indexes series by `SeriesKey`, caps the number of series, and evicts series that stopped reporting. It can attribute a series to an owner, a collector or an observer, and give each owner a quota of series.
- `TierStore` keeps coarser history for a few chosen metrics: one-minute and ten-minute buckets with their minimum, maximum, sum and count, for days after the raw ring has forgotten the points.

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

## Statistics

`stats` holds two streaming primitives that detectors and calibration use, written here and with no dependency beyond `serde`.

- `Ewma` is an exponentially weighted moving average defined by a half-life in seconds. The weight of the past decays with the time between two points, so irregular spacing and gaps need no special case: after a gap of ten half-lives the old value counts for about a thousandth. A value that is not finite is refused (`EwmaOutcome::NotFinite`) and never absorbed, a point older than the last one is refused, and a second point at the same instant adds nothing.
- `QuantileSketch` is a log-bucketed sketch with a fixed relative error. A quantile it returns is within `relative_error` of the exact value at that rank, between 0.1% and 10%, 1% by default. Count, minimum and maximum are exact, and the quantile of 0 and of 1 are the exact extremes. A value with a magnitude below `MIN_VALUE` (1e-9) shares one bucket with zero and is answered as 0, so the error there is absolute. Negative values have their own buckets, mirrored. The number of buckets is bounded (2048 by default, 4096 at most): above the bound the lowest bucket is merged into the next one, which gives up accuracy for the lowest ranks only, and `guaranteed(q)` says whether a quantile is still inside the bound. Two sketches with the same relative error merge, and the merge equals the sketch of the concatenation, also after a collapse.

```rust
use sysora_event_engine::QuantileSketch;

let mut sketch = QuantileSketch::with_defaults();
for step in 1..=1_000_u32 {
    sketch.insert(f64::from(step));
}
let p99 = sketch.quantile(0.99).unwrap();
assert!((p99 - 990.0).abs() <= 0.01 * 990.0);
assert_eq!(sketch.count(), 1_000);
assert_eq!(sketch.max(), Some(1_000.0));
```

The state of a sketch serializes with serde as `SketchState`, version 1. Decoding refuses an unknown version, a relative error or a bucket limit outside the allowed range, more buckets than 4096 (while reading, before they are stored), unordered or empty buckets, counts that do not add up, and extremes that do not fit the buckets. Memory is the one `Vec` of 16-byte buckets: at most `QuantileSketch::memory_bound(max_buckets)` bytes, which is 2,160 bytes for 64 buckets, 65,648 bytes for 2048 and 131,184 bytes for 4096. The test `cargo test -p sysora-event-engine --test stats_memory -- --nocapture` reads the capacity after every insert of 300,000 values spread over 26 decades and prints the largest one: 2,128, 65,616 and 131,152 bytes. That is the size of the single allocation as requested, not a reading from the allocator.

## Limits

Memory is bounded by `capacity_per_series * max_series` points. A sample for a new series is rejected once `max_series` is reached, and the rejection is counted, so a runaway label set shows up in the totals instead of in the process size.

## Owners and quotas

`SeriesStore::ingest_owned` attributes the series that a call creates to a named owner. With `Quotas`, an owner cannot hold more series than its quota, so a growing number of cgroups or interfaces cannot take the series that are left for the others. A sample that would create a series over the quota is rejected with `IngestOutcome::OwnerQuota` and counted, per owner in `owner_usage` and in total in `StoreTotals::rejected_by_owner_quota`. A series that exists keeps accepting samples, whatever its owner holds. Samples ingested without an owner are limited only by `max_series`, and an owner whose name does not fit in the table of `MAX_OWNERS` owners is ingested without an owner and counted in `StoreTotals::owners_not_tracked`. Evicting a series gives its slot back to its owner.

## Freshness of a slow source

A series is stale when its newest point is older than the `max_age` of the `Freshness` that an observer passes. A source that runs less often than the agent's interval would be stale between two of its points. `SeriesStore::set_owner_period` tells the series of an owner how often they are fed, and a series then accepts an age of one and a half periods, or the `max_age` if that is longer. The period never narrows the age, a series without a period behaves exactly as before, and `evict_stale` waits for three periods or for its time to live, whichever is longer.

## Tiers

```rust
use std::collections::BTreeSet;

use sysora_event_engine::{SeriesStore, StoreLimits, TierConfig};
use sysora_telemetry::{Metric, Sample, SeriesKey, Timestamp, Unit};

const AVAILABLE: Metric = Metric::gauge("mem.available_bytes", Unit::Bytes);

let tiers = TierConfig {
    metrics: BTreeSet::from(["mem.available_bytes".to_owned()]),
    ..TierConfig::default()
};
let mut store = SeriesStore::new(StoreLimits::default()).with_tiers(tiers).unwrap();
for minute in 0..1_000_u64 {
    let at = Timestamp::from_unix_millis(minute * 60_000);
    store.ingest(&[Sample::new(&AVAILABLE, 1.0e9 - 1.0e5 * minute as f64, at)]);
}

let key = SeriesKey::bare("mem.available_bytes");
assert_eq!(store.get(&key).unwrap().len(), 360);
let history = store.tiers().unwrap().window(&key, 0, 1_000).unwrap();
assert_eq!(history.len(), 1_000);
assert!(history.trend().unwrap().slope_per_second < 0.0);
```

Only the metrics named in `TierConfig::metrics` are tiered, and only samples that the raw series accepted. A bucket holds the minimum, the maximum, the sum and the count of the points of its minute or ten minutes, and `Bucket::mean` is the sum over the count. The defaults are 1,440 one-minute buckets, 24 hours, and 1,008 ten-minute buckets, 7 days, for at most 64 series. A bucket takes 32 bytes, so the reserved size is 64 × 2,448 × 32 = 5,013,504 bytes, and every ring is allocated when its series is first seen, so the size does not grow afterwards. `TierConfig::validate` refuses a layout that would reserve more than `MAX_DECLARED_BYTES`, 64 MiB. A series beyond the cap is not tiered and is counted in `TierTotals::rejected_series`. A point older than the newest bucket, which only a clock step can produce, is counted in `late_points` and not merged.

`TierStore::window` turns the bucket means of a tier into a `Window`, so the trend and the robust statistics work on days of history as they do on raw points. `export` and `import` move the buckets in and out as plain values, and `import` checks every bucket (alignment, order, finite values, a mean between the minimum and the maximum) and applies nothing if one is wrong. `suspend` drops the buckets and stops recording, which is how the governor gives the memory back, and `resume` starts again from empty.
