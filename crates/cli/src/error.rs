use std::error::Error;
use std::io;

use sysora_agent::{AgentError, ConfigError, StatusError, TraceError};
use sysora_models::PackError;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CliError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Agent(#[from] AgentError),
    #[error(transparent)]
    Status(#[from] StatusError),
    #[error(transparent)]
    Trace(#[from] TraceError),
    #[error("cannot open the model pack")]
    Pack(#[from] PackError),
    #[error("cannot write the output")]
    Output(#[from] io::Error),
    #[error("cannot encode the output")]
    Encode(#[from] serde_json::Error),
    #[error("cannot start logging")]
    Logging(#[source] Box<dyn Error + Send + Sync>),
}

pub fn report(error: &dyn Error) -> String {
    let mut message = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        let text = cause.to_string();
        if !message.contains(&text) {
            message.push_str(": ");
            message.push_str(&text);
        }
        source = cause.source();
    }
    message
}

impl CliError {
    pub fn is_broken_pipe(&self) -> bool {
        matches!(self, Self::Output(source) if source.kind() == io::ErrorKind::BrokenPipe)
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::io;

    use super::{CliError, report};

    #[test]
    fn a_closed_pipe_is_recognised() {
        let closed = CliError::from(io::Error::from(io::ErrorKind::BrokenPipe));
        assert!(closed.is_broken_pipe());
        let other = CliError::from(io::Error::from(io::ErrorKind::PermissionDenied));
        assert!(!other.is_broken_pipe());
    }

    #[test]
    fn messages_name_the_step_and_the_cause_is_kept_as_the_source() {
        let error = CliError::from(io::Error::other("disk full"));
        assert_eq!(error.to_string(), "cannot write the output");
        assert_eq!(error.source().map(ToString::to_string).as_deref(), Some("disk full"));
    }

    #[test]
    fn reports_join_the_causes_without_repeating_them() {
        let error = CliError::from(io::Error::other("disk full"));
        assert_eq!(report(&error), "cannot write the output: disk full");
        let repeated = sysora_agent::StatusError::Read {
            path: "/run/sysora/status.json".into(),
            source: io::Error::other("no such file"),
        };
        assert_eq!(report(&repeated), "cannot read /run/sysora/status.json: no such file");
    }
}
