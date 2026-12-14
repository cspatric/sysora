use std::io;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum PromptError {
    #[error("the prompt was cancelled")]
    Cancelled,
    #[error("the terminal was interrupted by a signal")]
    Interrupted,
    #[error("an interactive terminal is required")]
    NotInteractive,
    #[error("the input ended before the prompt was answered")]
    EndOfInput,
    #[error("cannot use the terminal")]
    Io(#[from] io::Error),
}

impl PromptError {
    pub fn is_cancellation(&self) -> bool {
        matches!(self, Self::Cancelled | Self::Interrupted)
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::io;

    use super::PromptError;

    #[test]
    fn cancellations_are_told_apart_from_failures() {
        assert!(PromptError::Cancelled.is_cancellation());
        assert!(PromptError::Interrupted.is_cancellation());
        assert!(!PromptError::NotInteractive.is_cancellation());
        assert!(!PromptError::EndOfInput.is_cancellation());
    }

    #[test]
    fn io_errors_keep_their_cause() {
        let error = PromptError::from(io::Error::other("closed"));
        assert_eq!(error.to_string(), "cannot use the terminal");
        assert_eq!(error.source().map(ToString::to_string).as_deref(), Some("closed"));
    }
}
