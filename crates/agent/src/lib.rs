#![doc = include_str!("../README.md")]

mod agent;
mod budget;
mod cadence;
mod config;
mod error;
mod governor;
mod jsonl;
pub mod metric;
mod models;
mod publisher;
mod recorder;
mod replay;
mod schedule;
mod shutdown;
mod sink;
mod status;
mod tick;
mod trace;

pub use agent::{Agent, AgentBuilder};
pub use budget::{BudgetConfig, BudgetProblem};
pub use cadence::{
    AdaptiveSettings, Cadence, MAX_MULTIPLE, ScheduleConfig, SchedulePolicy, ScheduleProblem,
    SourceOverride,
};
pub use config::{
    AgentSection, Config, LogFormat, LoggingConfig, ModelsConfig, RecorderConfig, SinkConfig,
    StatusConfig, StoreConfig,
};
pub use error::{AgentError, ConfigError, ConfigProblem, SinkError, StatusError, TraceError};
pub use governor::{
    Change, ExitRequest, Governor, GovernorReport, Level, Limits, Pressure, Reading, Stretch,
    WindowSummary,
};
pub use jsonl::{JsonLinesSink, RotatingFile};
pub use models::ModelsStatus;
pub use publisher::SinkStatus;
pub use recorder::RecorderStatus;
pub use replay::{ReplayReport, replay};
pub use shutdown::Shutdown;
pub use sink::{Header, MemorySink, RECORD_SCHEMA, Record, Resource, Sink};
pub use status::{
    CollectorReport, CollectorState, Liveness, StatusFile, StatusReport, StoreReport,
};
pub use tick::TickReport;
pub use trace::{Observation, TRACE_SCHEMA, TraceHeader, TraceReader, TraceStats, TraceWriter};
