use std::io;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum DbusError {
    #[error("cannot reach the bus at {path}: {source}")]
    Connect { path: String, source: io::Error },
    #[error("the bus did not answer within the deadline")]
    Deadline,
    #[error("the connection to the bus failed: {0}")]
    Io(#[source] io::Error),
    #[error("the bus closed the connection")]
    Closed,
    #[error("the bus refused the EXTERNAL authentication: {0}")]
    AuthRejected(String),
    #[error("unexpected authentication reply: {0}")]
    AuthProtocol(String),
    #[error("a message of {size} bytes is larger than the limit of {limit} bytes")]
    MessageTooLarge { size: u64, limit: usize },
    #[error("malformed message: {0}")]
    Malformed(String),
    #[error("limit exceeded: {0}")]
    LimitExceeded(&'static str),
    #[error("the method {interface}.{member} is not on the read-only list")]
    MethodNotAllowed { interface: String, member: String },
    #[error("invalid call: {0}")]
    InvalidCall(String),
    #[error("the bus answered with the error {name}")]
    Remote { name: String, message: String },
    #[error("unexpected reply: {0}")]
    UnexpectedReply(String),
}

impl DbusError {
    pub(crate) fn malformed(reason: impl Into<String>) -> Self {
        Self::Malformed(reason.into())
    }

    pub fn is_remote(&self, name: &str) -> bool {
        matches!(self, Self::Remote { name: found, .. } if found == name)
    }

    pub fn io_kind(&self) -> Option<io::ErrorKind> {
        match self {
            Self::Connect { source, .. } | Self::Io(source) => Some(source.kind()),
            Self::Deadline => Some(io::ErrorKind::TimedOut),
            Self::Closed => Some(io::ErrorKind::UnexpectedEof),
            _ => None,
        }
    }
}

pub(crate) fn timed_out(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
}
