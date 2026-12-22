#![doc = include_str!("../README.md")]

mod discovery;
mod git;
mod language;
mod patch;
mod path;
mod root;
mod search;
#[cfg(feature = "syntax")]
mod syntax;
mod text;
mod workspace;

pub use discovery::{
    CommandCandidate, Discovery, DiscoveryOptions, EntryPoint, LanguageShare, Manifest, SourceFile,
    TestLocation, discover_files, discover_worktree, is_ci_path, is_test_path,
};
pub use git::{
    AuthorSummary, BlameCommit, BlameLine, BlameOptions, BlameOutcome, Change, Commit, DiffOptions,
    DiffOutcome, EntryType, FileActivity, GitError, GitLimits, Head, ID_BYTES, ID_HEX_LENGTH,
    LogEntry, LogOptions, LogOutcome, MAX_LOG_COUNT, ObjectId, ObjectKind, RawObject, Reference,
    Repository, RepositoryInfo, Signature, Status, StatusEntry, StatusKind, StatusOptions, Tag,
    TreeEntry, TreeFile, TreeListing, Truncation, summarize_authors, summarize_files,
};
pub use language::Language;
pub use patch::{
    AppliedFile, ApplyAction, ApplyOptions, ApplyReport, FileChange, FileContent, FileKind,
    FilePatch, Hunk, HunkLine, LineOp, MAX_CONTEXT, Patch, PatchError, PatchLimits, apply_patch,
    diff_workspace, generate_patch, parse_patch,
};
pub use path::{MAX_COMPONENT_BYTES, MAX_PATH_BYTES, PathError, RelativePath, is_plain_name};
pub use root::{
    EntryKind, Metadata, RootError, Walk, WalkEntry, WalkLimits, WorkspaceRoot, WriteMode,
};
pub use search::{
    SearchError, SearchMatch, SearchOptions, SearchOutcome, SearchTruncation, search_worktree,
};
#[cfg(feature = "syntax")]
pub use syntax::{
    CaptureInfo, FileSymbol, Outline, QueryMatchInfo, QueryOutcome, QueryStop, Support, Symbol,
    SymbolKind, SymbolSearchOptions, SymbolSearchOutcome, SyntaxError, SyntaxLimits, is_compiled,
    outline, outline_path, run_query, run_query_path, supported_languages, symbols_in_worktree,
};
pub use workspace::{MaterializeOptions, MaterializeReport, WorkspaceError};
