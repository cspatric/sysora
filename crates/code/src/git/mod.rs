mod blame;
mod config;
mod delta;
mod error;
mod id;
mod index;
mod limits;
mod log;
mod loose;
mod object;
mod odb;
mod pack;
mod refs;
mod repo;
mod rev;
mod status;
#[cfg(test)]
pub(crate) mod testkit;
mod tree;

pub use blame::{BlameCommit, BlameLine, BlameOptions, BlameOutcome};
pub use error::GitError;
pub use id::{ID_BYTES, ID_HEX_LENGTH, ObjectId, ObjectKind};
pub use limits::GitLimits;
pub use log::{
    AuthorSummary, FileActivity, LogEntry, LogOptions, LogOutcome, MAX_LOG_COUNT, Truncation,
    summarize_authors, summarize_files,
};
pub use loose::RawObject;
pub use object::{Commit, EntryType, Signature, Tag, TreeEntry};
pub use refs::{Head, Reference};
pub use repo::{Repository, RepositoryInfo};
pub use status::{Status, StatusEntry, StatusKind, StatusOptions};
pub use tree::{Change, DiffOptions, DiffOutcome, TreeFile, TreeListing};

#[cfg(test)]
mod tests;
