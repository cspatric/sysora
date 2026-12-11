#![doc = include_str!("../README.md")]

mod ring_buffer;
mod series;
mod store;
mod window;

pub use ring_buffer::RingBuffer;
pub use series::{Point, PushOutcome, Series};
pub use store::{IngestOutcome, IngestReport, SeriesStore, StoreLimits, StoreTotals};
pub use window::{Trend, Window};
