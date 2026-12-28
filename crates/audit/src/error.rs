use std::io;
use std::path::PathBuf;

use thiserror::Error;

use crate::key::KeyError;

#[derive(Debug, Error)]
pub enum AuditError {
    #[error("cannot read {}", .path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot write {}", .path.display())]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{} is in use by another writer", .0.display())]
    Locked(PathBuf),
    #[error("{} already holds an audit chain, which cannot be replaced", .0.display())]
    AlreadyInitialized(PathBuf),
    #[error("{} holds no audit chain, create one with `sysora audit init`", .0.display())]
    NotInitialized(PathBuf),
    #[error("the chain state in {} is unusable: {reason}", .path.display())]
    State { path: PathBuf, reason: String },
    #[error("the audit log in {} contradicts its chain state: {reason}", .path.display())]
    Inconsistent { path: PathBuf, reason: String },
    #[error(
        "the audit log in {} is damaged at segment {segment}, line {line}: {reason}",
        .path.display()
    )]
    Damaged { path: PathBuf, segment: u32, line: u64, reason: String },
    #[error(
        "the audit directory {} is writable by group or others, its mode is {mode:03o}",
        .path.display()
    )]
    UnsafeDirectory { path: PathBuf, mode: u32 },
    #[error("the audit entry would be {size} bytes, the limit is {limit}")]
    EntryTooLarge { size: usize, limit: usize },
    #[error("cannot encode the audit entry")]
    Encode(#[source] serde_json::Error),
    #[error("the audit configuration is invalid: {0}")]
    Config(String),
    #[error("the writer stopped after a failed write, open the chain again")]
    Poisoned,
    #[error(transparent)]
    Key(#[from] KeyError),
}

impl AuditError {
    pub(crate) fn read(path: impl Into<PathBuf>, source: io::Error) -> Self {
        Self::Read { path: path.into(), source }
    }

    pub(crate) fn write(path: impl Into<PathBuf>, source: io::Error) -> Self {
        Self::Write { path: path.into(), source }
    }
}
