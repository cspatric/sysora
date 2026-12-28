use std::io;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum SpoolError {
    #[error("spool i/o failure: {0}")]
    Io(#[from] io::Error),
    #[error("invalid spool configuration: {0}")]
    Config(String),
    #[error("a record of {len} bytes is above the limit of {max} bytes")]
    TooLarge { len: usize, max: u32 },
    #[error("another process is using the spool directory")]
    Locked,
}
