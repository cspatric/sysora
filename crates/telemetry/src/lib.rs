#![doc = include_str!("../README.md")]

mod capability;
mod convert;
pub mod duration;
mod gap;
mod labels;
mod metric;
mod sample;
mod series_key;
mod time;
mod unit;

pub use capability::{
    Capabilities, CapabilityCounts, CapabilityReport, CapabilityState, CapabilityStatus, Change,
    DEFAULT_SIGNAL_LIMIT, Reason, ReasonCode,
};
pub use convert::{count_as_f64, lossy_f64};
pub use gap::GapReason;
pub use labels::{Label, Labels};
pub use metric::{Metric, MetricKind};
pub use sample::Sample;
pub use series_key::SeriesKey;
pub use time::Timestamp;
pub use unit::Unit;
