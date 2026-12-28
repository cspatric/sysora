#![doc = include_str!("../README.md")]

mod error;
mod exporter;
mod model;
mod otlp;
mod settings;

pub use error::OtelError;
pub use exporter::{Counters, ExportStats, Exporter, TestReport};
pub use model::{LogEntry, MetricPoint, Severity, Value};
pub use otlp::SCOPE;
pub use settings::{MAX_BATCH, MAX_QUEUE, MAX_RETRIES, OtelSettings, Signal};
pub use sysora_secret::Resolver;
