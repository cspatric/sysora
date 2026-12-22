use std::io;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum HubError {
    #[error("invalid Hub configuration: {0}")]
    Config(String),
    #[error("the Hub store failed: {0}")]
    Store(#[from] rusqlite::Error),
    #[error("i/o failure: {0}")]
    Io(#[from] io::Error),
    #[error("certificate failure: {0}")]
    Pki(String),
    #[error("{0}")]
    Transport(#[from] sysora_transport::TransportError),
    #[error("the request is not valid: {0}")]
    Request(String),
    #[error("not found")]
    NotFound,
    #[error("{0}")]
    Missing(String),
}
