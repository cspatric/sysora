use std::io;
use std::path::PathBuf;
use std::time::Duration;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigProblem {
    #[error("agent.interval must be at least {minimum:?}")]
    IntervalTooShort { minimum: Duration },
    #[error("store.max_series must be greater than zero")]
    NoSeries,
    #[error("store.stale_after must be at least three times agent.interval")]
    StaleTooShort,
    #[error("store.tiers is not valid: {0}")]
    Tiers(String),
    #[error("store.baselines.path is empty")]
    EmptyBaselinePath,
    #[error("store.baselines.save_every must be at least one minute")]
    BaselineSaveTooOften,
    #[error("store.baselines keeps the history of the tiers, so it needs store.tiers.enabled")]
    BaselinesNeedTiers,
    #[error("a file sink has an empty path")]
    EmptySinkPath,
    #[error("a file sink has max_bytes set to zero")]
    EmptySinkLimit,
    #[error("status.path is empty")]
    EmptyStatusPath,
    #[error("models.memory_budget_mb must be greater than zero")]
    NoModelBudget,
    #[error("models.raise_after and models.clear_after must be at least 1")]
    ModelPersistence,
    #[error("models.cooldown must be at most 7d")]
    ModelCooldown,
    #[error("models.state is empty")]
    EmptyModelState,
    #[error("models.calibration = \"host\": {0}")]
    ModelCalibration(sysora_observers::CalibrationProblem),
    #[error("recorder.path is empty")]
    EmptyRecorderPath,
    #[error("recorder.max_bytes must be greater than zero")]
    EmptyRecorderLimit,
    #[error("collectors.cgroup.names.socket is empty")]
    EmptyNamesSocket,
    #[error("collectors.cgroup.names.timeout must be greater than zero")]
    NoNamesTimeout,
    #[error("{0}")]
    CollectorSetting(String),
    #[error(transparent)]
    Graph(#[from] sysora_graph::SettingsProblem),
    #[error(transparent)]
    Investigation(#[from] sysora_cognition::SettingsProblem),
    #[error("investigation.enabled needs graph.enabled and collectors.process.scan")]
    InvestigationNeedsGraph,
    #[error(transparent)]
    ProcessScan(#[from] sysora_collectors::ProcessSettingsProblem),
    #[error(transparent)]
    CgroupDiscovery(#[from] sysora_collectors::DiscoveryProblem),
    #[error("logging.level {0:?} is not one of error, warn, info, debug, trace")]
    LogLevel(String),
    #[error("{0}")]
    Hub(String),
    #[error(transparent)]
    Observers(#[from] sysora_observers::ConfigError),
    #[error(transparent)]
    Schedule(#[from] crate::ScheduleProblem),
    #[error(transparent)]
    Budget(#[from] crate::BudgetProblem),
    #[error(transparent)]
    Flow(#[from] crate::FlowProblem),
    #[error(transparent)]
    Privacy(#[from] sysora_redact::PrivacyProblem),
    #[error(transparent)]
    Sampling(#[from] sysora_redact::SamplingProblem),
    #[error(transparent)]
    Trust(#[from] sysora_trust::TrustProblem),
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("cannot read {}: {source}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("invalid configuration: {0}")]
    Syntax(#[from] toml::de::Error),
    #[error("{0}")]
    Invalid(#[from] ConfigProblem),
    #[error("cannot render the configuration: {0}")]
    Render(#[from] toml::ser::Error),
}

#[derive(Debug, Error)]
pub enum SinkError {
    #[error("cannot write to {target}: {source}")]
    Write {
        target: String,
        #[source]
        source: io::Error,
    },
    #[error("cannot encode a record: {0}")]
    Encode(#[from] serde_json::Error),
}

#[derive(Debug, Error)]
pub enum StatusError {
    #[error("cannot read {}: {source}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot write {}: {source}", path.display())]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{} is not a valid status file: {source}", path.display())]
    Decode {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("cannot encode the status report: {0}")]
    Encode(#[from] serde_json::Error),
}

#[derive(Debug, Error)]
pub enum TraceError {
    #[error("cannot read {}: {source}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot write {target}: {source}")]
    Write {
        target: String,
        #[source]
        source: io::Error,
    },
    #[error("cannot encode a trace line: {0}")]
    Encode(#[source] serde_json::Error),
    #[error("line {line} is not a valid trace line: {source}")]
    Decode {
        line: usize,
        #[source]
        source: serde_json::Error,
    },
    #[error("the trace is empty")]
    Empty,
    #[error("the first line of the trace is not a header")]
    MissingHeader,
    #[error("the trace has schema {found} and this build reads schema {supported}")]
    Schema { found: u32, supported: u32 },
    #[error("line {line} is a second header, and a trace file holds the rounds of one run")]
    RepeatedHeader { line: usize },
    #[error("line {line} refers to series {id}, which the trace never declared")]
    UnknownSeries { line: usize, id: u32 },
    #[error("cannot read the trace: {0}")]
    Io(#[from] io::Error),
}

#[derive(Debug, Error)]
pub enum AgentError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Observers(#[from] sysora_observers::ConfigError),
    #[error(transparent)]
    Sink(#[from] SinkError),
    #[error(transparent)]
    Trace(#[from] TraceError),
    #[error("cannot install the signal handlers: {0}")]
    Signals(#[source] io::Error),
    #[error("cannot start a sink thread: {0}")]
    Workers(#[source] io::Error),
}
