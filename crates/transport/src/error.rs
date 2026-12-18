use std::io;

use sysora_protocol::{DecodeError, EncodeError, ErrorFrame};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("i/o failure: {0}")]
    Io(io::Error),
    #[error("the operation timed out")]
    Timeout,
    #[error("the connection is closed")]
    Closed,
    #[error("the peer refused the connection: {0}")]
    Refused(String),
    #[error("tls failure: {0}")]
    Tls(String),
    #[error("the peer sent an invalid frame: {0}")]
    Decode(#[from] DecodeError),
    #[error("the message cannot be sent: {0}")]
    Encode(#[from] EncodeError),
    #[error("the peer reported {} ({})", .0.code.name(), .0.message)]
    Peer(ErrorFrame),
    #[error("expected {expected} but received {received}")]
    Unexpected { expected: &'static str, received: &'static str },
    #[error("the peer broke the protocol: {0}")]
    Protocol(String),
    #[error("invalid configuration: {0}")]
    Config(String),
    #[error("credential problem: {0}")]
    Credential(String),
}

impl From<io::Error> for TransportError {
    fn from(error: io::Error) -> Self {
        if let Some(inner) =
            error.get_ref().and_then(|source| source.downcast_ref::<rustls::Error>())
        {
            return match inner {
                rustls::Error::AlertReceived(alert) => {
                    TransportError::Refused(format!("{alert:?}"))
                }
                other => TransportError::Tls(other.to_string()),
            };
        }
        match error.kind() {
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => TransportError::Timeout,
            io::ErrorKind::UnexpectedEof
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::BrokenPipe => TransportError::Closed,
            _ => TransportError::Io(error),
        }
    }
}

impl From<rustls::Error> for TransportError {
    fn from(error: rustls::Error) -> Self {
        TransportError::Tls(error.to_string())
    }
}
