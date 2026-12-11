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
    #[error("a file sink has an empty path")]
    EmptySinkPath,
    #[error("a file sink has max_bytes set to zero")]
    EmptySinkLimit,
    #[error("status.path is empty")]
    EmptyStatusPath,
    #[error("models.memory_budget_mb must be greater than zero")]
    NoModelBudget,
    #[error("logging.level {0:?} is not one of error, warn, info, debug, trace")]
    LogLevel(String),
    #[error(transparent)]
    Observers(#[from] sysora_observers::ConfigError),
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
pub enum AgentError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Observers(#[from] sysora_observers::ConfigError),
    #[error(transparent)]
    Sink(#[from] SinkError),
    #[error("cannot install the signal handlers: {0}")]
    Signals(#[source] io::Error),
}
