use thiserror::Error;

#[derive(Debug, Error)]
pub enum OtelError {
    #[error("invalid OpenTelemetry export settings: {0}")]
    Settings(String),
    #[error("cannot start the export thread: {0}")]
    Thread(#[from] std::io::Error),
}
