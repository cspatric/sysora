#![doc = include_str!("../README.md")]

mod observed;
mod ring_buffer;
mod series;
mod store;
mod window;

pub use observed::{Freshness, Observed, Unavailable};
pub use ring_buffer::RingBuffer;
pub use series::{
    CLOCK_STEP_TOLERANCE, GapReason, Interruption, Point, PushOutcome, Series, SeriesState,
};
pub use store::{IngestOutcome, IngestReport, SeriesStore, StoreLimits, StoreTotals};
pub use window::{Trend, Window};
