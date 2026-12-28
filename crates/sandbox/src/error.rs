use thiserror::Error;

use crate::tier::Tier;

#[derive(Debug, Error)]
pub enum SandboxError {
    #[error("invalid settings: {0}")]
    InvalidSettings(String),
    #[error("the workspace {0} is not a directory")]
    BadWorkspace(String),
    #[error("a tier of at least {required:?} is required and the best available is {best}")]
    TierTooWeak { required: Tier, best: String },
    #[error("backend {0} is not available: {1}")]
    BackendUnavailable(String, String),
    #[error("the sandbox helper could not be started: {0}")]
    HelperStart(String),
    #[error("the sandbox could not be set up: {0}")]
    Setup(String),
    #[error("the helper returned an unusable reply: {0}")]
    BadReply(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}
