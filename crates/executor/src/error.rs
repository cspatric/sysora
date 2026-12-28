use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ActionError {
    #[error("the parameters are not valid: {0}")]
    Parameters(String),
    #[error("{0}")]
    Unsupported(String),
    #[error("the target is not the one the request named: {0}")]
    Identity(String),
    #[error("{0}")]
    Host(String),
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum Refusal {
    #[error("no action is named `{0}` in the catalog")]
    UnknownAction(String),
    #[error("the parameters do not fit the action: {0}")]
    Parameters(String),
    #[error("the authority could not be reached or answered badly: {0}")]
    AuthorityUnavailable(String),
    #[error("the authority denied the action: {0}")]
    Denied(String),
    #[error("the approval was refused: {0}")]
    Approval(String),
    #[error("{0}")]
    Action(String),
    #[error("no record `{0}` exists")]
    UnknownRecord(String),
    #[error("the record `{0}` was already rolled back")]
    AlreadyRolledBack(String),
    #[error("the action cannot be rolled back: {0}")]
    NotReversible(String),
}

#[derive(Debug, Error)]
pub enum ExecutorError {
    #[error("refused: {0}")]
    Refused(Refusal),
    #[error("the audit log failed, nothing was done: {0}")]
    Audit(#[from] sysora_audit::AuditError),
    #[error("the state of the executor cannot be used: {0}")]
    State(String),
}
