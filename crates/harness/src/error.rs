use thiserror::Error;

#[derive(Debug, Error)]
pub enum SessionError {
    #[error("the session id must be 1 to 64 characters of a-z, 0-9 and `-`")]
    BadId,
    #[error("the session `{0}` already exists")]
    Exists(String),
    #[error("no session `{0}` exists")]
    Unknown(String),
    #[error("cannot use the session store: {0}")]
    Io(String),
    #[error("the log of the session is damaged at entry {0}")]
    Damaged(u64),
    #[error("the log of the session is larger than its limit")]
    TooLarge,
    #[error("an entry cannot be encoded: {0}")]
    Encode(String),
    #[error("a crash was injected at entry {0}")]
    Injected(u64),
}

#[derive(Debug, Error)]
pub enum HarnessError {
    #[error(transparent)]
    Session(#[from] SessionError),
    #[error("the audit log failed, the run stopped before acting: {0}")]
    Audit(#[from] sysora_audit::AuditError),
    #[error("the harness is not configured correctly: {0}")]
    Config(String),
    #[error("no approval is pending for the call `{0}`")]
    NoPending(String),
}
