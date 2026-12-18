#![doc = include_str!("../README.md")]

mod git;
mod path;
mod root;
mod search;

pub use git::{
    AuthorSummary, BlameCommit, BlameLine, BlameOptions, BlameOutcome, Change, Commit, DiffOptions,
    DiffOutcome, EntryType, FileActivity, GitError, GitLimits, Head, ID_BYTES, ID_HEX_LENGTH,
    LogEntry, LogOptions, LogOutcome, MAX_LOG_COUNT, ObjectId, ObjectKind, RawObject, Reference,
    Repository, RepositoryInfo, Signature, Status, StatusEntry, StatusKind, StatusOptions, Tag,
    TreeEntry, TreeFile, TreeListing, Truncation, summarize_authors, summarize_files,
};
pub use path::{MAX_COMPONENT_BYTES, MAX_PATH_BYTES, PathError, RelativePath, is_plain_name};
pub use root::{
    EntryKind, Metadata, RootError, Walk, WalkEntry, WalkLimits, WorkspaceRoot, WriteMode,
};
pub use search::{
    SearchError, SearchMatch, SearchOptions, SearchOutcome, SearchTruncation, search_worktree,
};
