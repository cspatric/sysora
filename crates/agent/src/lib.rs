#![doc = include_str!("../README.md")]

mod config;
mod error;
mod jsonl;
pub mod metric;
mod models;
mod publisher;
mod schedule;
mod shutdown;
mod sink;
mod status;
mod tick;

pub use config::{
    AgentSection, Config, LogFormat, LoggingConfig, ModelsConfig, SinkConfig, StatusConfig,
    StoreConfig,
};
pub use error::{AgentError, ConfigError, ConfigProblem, SinkError, StatusError};
pub use jsonl::{JsonLinesSink, RotatingFile};
pub use sink::{MemorySink, Record, Resource, Sink};
pub use models::ModelsStatus;
pub use publisher::SinkStatus;
pub use shutdown::Shutdown;
pub use status::{
    CollectorReport, CollectorState, Liveness, StatusFile, StatusReport, StoreReport,
};
pub use tick::TickReport;
