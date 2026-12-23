#![doc = include_str!("../README.md")]

mod observed;
mod owners;
mod ring_buffer;
mod series;
mod stats;
mod store;
mod tier;
mod window;

pub use observed::{Freshness, Observed, Unavailable};
pub use owners::{MAX_OWNERS, OwnerUsage, Quotas};
pub use ring_buffer::RingBuffer;
pub use series::{CLOCK_STEP_TOLERANCE, Interruption, Point, PushOutcome, Series, SeriesState};
pub use stats::{
    DEFAULT_MAX_BUCKETS, DEFAULT_RELATIVE_ERROR, Ewma, EwmaOutcome, MAX_BUCKETS,
    MAX_RELATIVE_ERROR, MIN_RELATIVE_ERROR, MIN_VALUE, QuantileSketch, SKETCH_VERSION,
    SketchInsert, SketchState, StatsError,
};
pub use store::{IngestOutcome, IngestReport, SeriesStore, StoreLimits, StoreTotals};
pub use sysora_telemetry::GapReason;
pub use tier::{
    BUCKET_BYTES, Bucket, Imported, MAX_DECLARED_BYTES, MAX_TIERS, SeriesTiers, TierConfig,
    TierError, TierOutcome, TierSpec, TierStore, TierTotals,
};
pub use window::{Trend, Window};
