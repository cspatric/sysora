use std::io;
use std::path::PathBuf;

use thiserror::Error;

use crate::definition::DefinitionError;
use crate::guard::GuardError;

#[derive(Debug, Error)]
pub enum LabError {
    #[error(transparent)]
    Definition(#[from] DefinitionError),
    #[error(transparent)]
    Guard(#[from] GuardError),
    #[error("{} cannot be used: {source}", .path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{fault} cannot run on this host: {reason}")]
    Unsupported { fault: String, reason: String },
    #[error("{0}")]
    Invalid(String),
    #[error("{program} failed: {detail}")]
    Command { program: String, detail: String },
    #[error("the run was interrupted")]
    Interrupted,
    #[error("cannot encode the output")]
    Encode(#[from] serde_json::Error),
    #[error("cannot render the output")]
    Render(#[from] toml::ser::Error),
    #[error("cannot write the output")]
    Output(#[source] io::Error),
}

impl LabError {
    pub fn io(path: impl Into<PathBuf>, source: io::Error) -> Self {
        Self::Io { path: path.into(), source }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid(message.into())
    }
}
