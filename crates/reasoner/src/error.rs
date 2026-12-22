use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ReasonerError {
    #[error("the reasoner role is not valid: {0}")]
    Role(String),
    #[error("the case file cannot be used: {0}")]
    Case(String),
    #[error("a tool could not be registered: {0}")]
    Registry(String),
    #[error("the policy cannot be used: {0}")]
    Policy(String),
    #[error("the session could not run: {0}")]
    Session(String),
    #[error("the host data cannot be prepared: {0}")]
    Host(String),
}
