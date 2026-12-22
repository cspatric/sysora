use std::io;

use thiserror::Error;

use super::id::{ObjectId, ObjectKind};
use crate::path::PathError;
use crate::root::RootError;

#[derive(Debug, Error)]
pub enum GitError {
    #[error("{path} is not a Git repository")]
    NotARepository { path: String },
    #[error("the repository uses {feature}, which this reader does not support")]
    Unsupported { feature: &'static str },
    #[error("object {id} is missing, the repository may be shallow, partial or use alternates")]
    MissingObject { id: ObjectId },
    #[error("object {id} is corrupt: {reason}")]
    CorruptObject { id: ObjectId, reason: &'static str },
    #[error("{file} is corrupt: {reason}")]
    CorruptFile { file: String, reason: &'static str },
    #[error("object {id} is larger than {limit} bytes")]
    ObjectTooLarge { id: ObjectId, limit: u64 },
    #[error("object {id} is a {found}, not a {expected}")]
    WrongKind { id: ObjectId, expected: ObjectKind, found: ObjectKind },
    #[error("the revision {spec:?} cannot be resolved: {reason}")]
    BadRevision { spec: String, reason: &'static str },
    #[error("the reference {name:?} is not valid")]
    BadReferenceName { name: String },
    #[error("{what} exceeds the limit of {limit}")]
    LimitExceeded { what: &'static str, limit: u64 },
    #[error("the time budget of the operation ran out")]
    OutOfTime,
    #[error("{path} does not exist in that revision")]
    PathMissing { path: String },
    #[error("{path} is not a text file")]
    BinaryFile { path: String },
    #[error("the repository is bare and has no working tree")]
    BareRepository,
    #[error("cannot read {what}: {source}")]
    Io {
        what: String,
        #[source]
        source: io::Error,
    },
    #[error(transparent)]
    Root(#[from] RootError),
    #[error(transparent)]
    Path(#[from] PathError),
}

impl GitError {
    pub(crate) fn io(what: impl Into<String>, source: io::Error) -> Self {
        Self::Io { what: what.into(), source }
    }
}
