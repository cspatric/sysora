use std::io;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConsoleError {
    #[error("the Console is not configured correctly: {0}")]
    Config(String),
    #[error("the Console cannot listen on {address}: {source}")]
    Listen { address: String, source: io::Error },
}
