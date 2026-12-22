use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoderError {
    #[error("{0}")]
    Usage(String),
    #[error("the source cannot be used: {0}")]
    Source(String),
    #[error("the workspace cannot be prepared: {0}")]
    Workspace(String),
    #[error("{what} exceeds the limit of {limit}")]
    LimitExceeded { what: &'static str, limit: u64 },
    #[error("the sandbox cannot run the tests: {0}")]
    Sandbox(String),
    #[error("the session failed: {0}")]
    Session(String),
    #[error("the artifacts cannot be written: {0}")]
    Artifacts(String),
    #[error("the forge refused or failed the request: {0}")]
    Forge(String),
    #[error("{0}")]
    Io(String),
}

impl CoderError {
    pub fn io(context: &str, error: &std::io::Error) -> Self {
        Self::Io(format!("{context}: {}", error.kind()))
    }
}

impl From<sysora_code::RootError> for CoderError {
    fn from(error: sysora_code::RootError) -> Self {
        Self::Workspace(error.to_string())
    }
}

impl From<sysora_code::GitError> for CoderError {
    fn from(error: sysora_code::GitError) -> Self {
        Self::Source(error.to_string())
    }
}

impl From<sysora_code::WorkspaceError> for CoderError {
    fn from(error: sysora_code::WorkspaceError) -> Self {
        Self::Workspace(error.to_string())
    }
}

impl From<sysora_code::PatchError> for CoderError {
    fn from(error: sysora_code::PatchError) -> Self {
        Self::Workspace(error.to_string())
    }
}

impl From<sysora_sandbox::SandboxError> for CoderError {
    fn from(error: sysora_sandbox::SandboxError) -> Self {
        Self::Sandbox(error.to_string())
    }
}
