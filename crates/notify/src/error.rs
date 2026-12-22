use thiserror::Error;

#[derive(Debug, Error)]
pub enum NotifyError {
    #[error("invalid notification settings: {0}")]
    Settings(String),
    #[error("there is no channel named `{0}`")]
    UnknownChannel(String),
    #[error("cannot start a delivery thread: {0}")]
    Thread(#[from] std::io::Error),
}
