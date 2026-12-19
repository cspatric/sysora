use std::io;

use sysora_spool::SpoolError;
use sysora_transport::TransportError;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum UplinkError {
    #[error("invalid Hub settings: {0}")]
    Config(String),
    #[error("the spool failed: {0}")]
    Spool(#[from] SpoolError),
    #[error("the Hub link failed: {0}")]
    Transport(#[from] TransportError),
    #[error("cannot start the uplink thread: {0}")]
    Spawn(#[source] io::Error),
}
