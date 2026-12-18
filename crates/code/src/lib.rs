#![doc = include_str!("../README.md")]

mod path;
mod root;

pub use path::{MAX_COMPONENT_BYTES, MAX_PATH_BYTES, PathError, RelativePath, is_plain_name};
pub use root::{
    EntryKind, Metadata, RootError, Walk, WalkEntry, WalkLimits, WorkspaceRoot, WriteMode,
};
