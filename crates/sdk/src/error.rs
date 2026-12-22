use std::io;

use sysora_transport::TransportError;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SdkError {
    #[error("the client is not configured correctly: {0}")]
    Config(String),
    #[error("cannot connect to the Hub: {0}")]
    Connect(io::Error),
    #[error("the secure connection to the Hub failed: {0}")]
    Transport(#[from] TransportError),
    #[error("the Hub did not answer in time: {0} timeout")]
    Timeout(&'static str),
    #[error("i/o failure while talking to the Hub: {0}")]
    Io(io::Error),
    #[error("the reply is larger than the {limit} bytes this client accepts")]
    TooLarge { limit: usize },
    #[error("the Hub sent a reply this client refuses: {0}")]
    Protocol(String),
    #[error("the Hub answered with the redirect {status}, which this client never follows")]
    Redirect { status: u16 },
    #[error("the Hub answered {status}: {message}")]
    Status { status: u16, message: String },
    #[error("the Hub refused the credential or the tenant: {message}")]
    Forbidden { message: String },
    #[error("the Hub sent JSON this client cannot read: {0}")]
    Json(String),
    #[error("{0}")]
    Limit(String),
}

impl SdkError {
    pub(crate) fn from_read(error: io::Error, phase: &'static str) -> Self {
        match error.kind() {
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => Self::Timeout(phase),
            _ => Self::Io(error),
        }
    }
}
