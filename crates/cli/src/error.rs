use std::error::Error;
use std::io;
use std::path::PathBuf;

use sysora_agent::{AgentError, ConfigError, StatusError, TraceError};
use sysora_models::PackError;
use sysora_prompt::PromptError;
use thiserror::Error;

use crate::commands::{InstallError, PredictError};
use crate::control::ControlError;
use crate::history::RecordsError;
use crate::init::SetupError;
use crate::service::ServiceError;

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
    #[cfg(feature = "harness")]
    #[error("{0}")]
    Harness(String),
    #[cfg(feature = "coder")]
    #[error("{0}")]
    Coder(String),
    #[error("cannot write the output")]
    Output(#[from] io::Error),
    #[error("cannot encode the output")]
    Encode(#[from] serde_json::Error),
    #[error("cannot start logging")]
    Logging(#[source] Box<dyn Error + Send + Sync>),
    #[error("cannot run the interactive setup")]
    Prompt(#[from] PromptError),
    #[error(transparent)]
    Setup(#[from] SetupError),
    #[error(transparent)]
    Control(#[from] ControlError),
    #[error(transparent)]
    Service(#[from] ServiceError),
    #[error(transparent)]
    Install(#[from] InstallError),
    #[cfg(feature = "sign")]
    #[error(transparent)]
    Sign(#[from] crate::commands::SignError),
    #[error(transparent)]
    Records(#[from] RecordsError),
    #[error(transparent)]
    Predict(#[from] PredictError),
    #[error(transparent)]
    Pull(#[from] sysora_registry::PullError),
    #[error(transparent)]
    Privacy(#[from] sysora_redact::PrivacyProblem),
    #[error(transparent)]
    Sampling(#[from] sysora_redact::SamplingProblem),
    #[error(transparent)]
    Trust(#[from] sysora_trust::TrustProblem),
    #[error("no incident has the id {0}, `sysora incidents --all` lists the ones that are known")]
    UnknownIncident(String),
    #[error(transparent)]
    Tooling(#[from] crate::tooling::ToolingError),
    #[error("cannot render the configuration")]
    Render(#[from] toml::ser::Error),
    #[error("cannot write {}", .path.display())]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{} already exists, pass --force to replace it (a backup is kept)", .0.display())]
    Exists(PathBuf),
    #[cfg(feature = "intelligence")]
    #[error("{0}")]
    Providers(String),
    #[cfg(feature = "reasoner")]
    #[error("{0}")]
    Reasoner(String),
    #[error("this build has no {0} support, build the cli with `--features {0}`")]
    FeatureDisabled(&'static str),
    #[error("cannot reach the Hub")]
    Hub(#[source] Box<dyn Error + Send + Sync>),
    #[error("the Hub answered {status}: {message}")]
    HubAnswer { status: u16, message: String },
    #[cfg(feature = "hub")]
    #[error("cannot run the Console")]
    Console(#[source] Box<dyn Error + Send + Sync>),
    #[error("the configuration did not read back as intended, so nothing was written")]
    Mismatch,
    #[error(
        "sysora init asks questions and needs a terminal, pass --non-interactive to use the defaults and the options instead"
    )]
    NeedsTerminal,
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
        match self {
            Self::Output(source) => source.kind() == io::ErrorKind::BrokenPipe,
            Self::Encode(source) => source.io_error_kind() == Some(io::ErrorKind::BrokenPipe),
            _ => false,
        }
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
    fn a_closed_pipe_is_recognised_when_json_was_being_written_to_it() {
        struct Closed;

        impl io::Write for Closed {
            fn write(&mut self, _bytes: &[u8]) -> io::Result<usize> {
                Err(io::Error::from(io::ErrorKind::BrokenPipe))
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let closed = CliError::from(serde_json::to_writer(Closed, &1).unwrap_err());
        assert!(closed.is_broken_pipe());
        let unsupported = std::collections::BTreeMap::from([((1, 2), 3)]);
        let other = CliError::from(serde_json::to_string(&unsupported).unwrap_err());
        assert!(!other.is_broken_pipe());
    }

    #[test]
    fn messages_name_the_step_and_the_cause_is_kept_as_the_source() {
        let error = CliError::from(io::Error::other("disk full"));
        assert_eq!(error.to_string(), "cannot write the output");
        assert_eq!(error.source().map(ToString::to_string).as_deref(), Some("disk full"));
    }

    #[test]
    fn the_setup_errors_say_what_to_do_next() {
        let exists = CliError::Exists("/etc/sysora/sysora.toml".into());
        assert_eq!(
            exists.to_string(),
            "/etc/sysora/sysora.toml already exists, pass --force to replace it (a backup is kept)"
        );
        let write = CliError::Write {
            path: "/etc/sysora/sysora.toml".into(),
            source: io::Error::from(io::ErrorKind::PermissionDenied),
        };
        assert_eq!(report(&write), "cannot write /etc/sysora/sysora.toml: permission denied");
        assert!(CliError::NeedsTerminal.to_string().contains("--non-interactive"));
        assert!(CliError::Mismatch.to_string().contains("nothing was written"));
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
