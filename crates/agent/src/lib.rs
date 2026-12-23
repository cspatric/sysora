#![doc = include_str!("../README.md")]

mod agent;
mod announce;
mod bounds;
mod budget;
mod cadence;
mod caps;
pub mod cases;
mod config;
mod error;
mod flow;
mod governor;
mod history;
mod hub;
mod investigation;
mod jsonl;
mod learned;
mod meter;
pub mod metric;
mod models;
mod outbound;
mod planner;
mod privacy;
mod profile;
mod publisher;
mod queue;
mod recorder;
mod reload;
mod replay;
mod schedule;
mod shutdown;
mod sink;
mod status;
mod tick;
mod trace;

pub use agent::{Agent, AgentBuilder, Exit};
pub use bounds::{Bound, BoundKind, POINT_BYTES, bounds, declared_memory_bytes};
pub use budget::{BudgetConfig, BudgetProblem};
pub use cadence::{Cadence, MAX_MULTIPLE, ScheduleConfig, ScheduleProblem, SourceOverride};
pub use config::{
    AgentSection, CalibrationMode, Config, LogFormat, LoggingConfig, ModelsConfig, RecorderConfig,
    SinkConfig, StatusConfig, StoreConfig,
};
pub use error::{AgentError, ConfigError, ConfigProblem, SinkError, StatusError, TraceError};
pub use flow::{
    FlowConfig, FlowProblem, MAX_FLUSH_TIMEOUT, MAX_SETTLE, MAX_SINK_QUEUE_RECORDS,
    RECORD_BYTES_ESTIMATE, SinkFlow,
};
pub use governor::{
    Change, ExitRequest, Governor, GovernorReport, Level, Limits, Pressure, Reading, Stretch,
    WindowSummary,
};
pub use history::{
    BASELINE_SCHEMA, BaselineError, BaselineSettings, BaselineStatus, HistoryStatus,
    MAX_BASELINE_BYTES, TierSettings, encode as encode_baselines,
};
pub use hub::{HubConfig, Redaction};
pub use jsonl::{JsonLinesSink, RotatingFile};
pub use learned::{CalibrationStatus, MAX_STATE_BYTES, SAVE_EVERY, StateFileStatus};
pub use models::ModelsStatus;
pub use outbound::Outbound;
pub use privacy::PrivacyStatus;
pub use profile::{EMA_WEIGHT, Stage, StageReport};
pub use publisher::SinkStatus;
pub use queue::DropPolicy;
pub use recorder::RecorderStatus;
pub use reload::{
    RELOADABLE_SECTIONS, RESTART_SECTIONS, Reload, ReloadOutcome, ReloadSource, ReloadStatus,
};
pub use replay::{ReplayReport, replay};
pub use shutdown::{Shutdown, Wake};
pub use sink::{Header, MemorySink, RECORD_SCHEMA, Record, Resource, Sink};
pub use status::{
    CapReport, CollectorReport, CollectorState, GovernorStatus, Liveness, Measured, Shed,
    SourceSchedule, StatusFile, StatusReport, StoreReport,
};
pub use tick::TickReport;
pub use trace::{Observation, TRACE_SCHEMA, TraceHeader, TraceReader, TraceStats, TraceWriter};
