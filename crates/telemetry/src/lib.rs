#![doc = include_str!("../README.md")]

mod convert;
pub mod duration;
mod labels;
mod metric;
mod sample;
mod series_key;
mod time;
mod unit;

pub use convert::{count_as_f64, lossy_f64};
pub use labels::{Label, Labels};
pub use metric::{Metric, MetricKind};
pub use sample::Sample;
pub use series_key::SeriesKey;
pub use time::Timestamp;
pub use unit::Unit;
