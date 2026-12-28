use thiserror::Error;

#[derive(Debug, Error)]
pub enum McpError {
    #[error("invalid configuration: {0}")]
    Config(String),
    #[error("message is {size} bytes, over the limit of {limit}")]
    MessageTooLarge { size: usize, limit: usize },
    #[error("malformed message: {0}")]
    Malformed(String),
    #[error("the server did not answer within {0} seconds")]
    Timeout(u64),
    #[error("the server closed the connection")]
    Closed,
    #[error("transport error: {0}")]
    Transport(String),
    #[error("the server returned an error {code}: {message}")]
    Remote { code: i64, message: String },
    #[error("{0} is not approved: {1}")]
    NotApproved(String, String),
    #[error("unknown tool {0}")]
    UnknownTool(String),
    #[error("too many items from the server: {0}")]
    TooMany(String),
    #[error("credential error: {0}")]
    Credential(String),
    #[error("state error: {0}")]
    State(String),
    #[error("refused: {0}")]
    Refused(String),
    #[error(transparent)]
    Sandbox(#[from] sysora_sandbox::SandboxError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}
