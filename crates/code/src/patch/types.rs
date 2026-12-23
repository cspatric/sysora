use thiserror::Error;

use crate::git::GitError;
use crate::path::{PathError, RelativePath};
use crate::root::RootError;

pub const MAX_CONTEXT: usize = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchLimits {
    pub max_patch_bytes: usize,
    pub max_files: usize,
    pub max_hunks_per_file: usize,
    pub max_total_lines: usize,
    pub max_line_bytes: usize,
    pub max_file_bytes: u64,
    pub max_total_bytes: u64,
}

impl Default for PatchLimits {
    fn default() -> Self {
        Self {
            max_patch_bytes: 1024 * 1024,
            max_files: 100,
            max_hunks_per_file: 1000,
            max_total_lines: 50_000,
            max_line_bytes: 64 * 1024,
            max_file_bytes: 4 * 1024 * 1024,
            max_total_bytes: 16 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Modify,
    Create,
    Delete,
    Rename,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineOp {
    Context,
    Add,
    Remove,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HunkLine {
    pub op: LineOp,
    pub text: Vec<u8>,
    pub newline: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: usize,
    pub old_len: usize,
    pub new_start: usize,
    pub new_len: usize,
    pub lines: Vec<HunkLine>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilePatch {
    pub kind: FileKind,
    pub old_path: Option<RelativePath>,
    pub new_path: Option<RelativePath>,
    pub old_mode: Option<u32>,
    pub new_mode: Option<u32>,
    pub hunks: Vec<Hunk>,
}

impl FilePatch {
    pub fn target(&self) -> Option<&RelativePath> {
        self.new_path.as_ref().or(self.old_path.as_ref())
    }

    #[must_use]
    pub fn reversed(&self) -> Self {
        let kind = match self.kind {
            FileKind::Create => FileKind::Delete,
            FileKind::Delete => FileKind::Create,
            other => other,
        };
        let hunks = self
            .hunks
            .iter()
            .map(|hunk| Hunk {
                old_start: hunk.new_start,
                old_len: hunk.new_len,
                new_start: hunk.old_start,
                new_len: hunk.old_len,
                lines: hunk
                    .lines
                    .iter()
                    .map(|line| HunkLine {
                        op: match line.op {
                            LineOp::Add => LineOp::Remove,
                            LineOp::Remove => LineOp::Add,
                            LineOp::Context => LineOp::Context,
                        },
                        text: line.text.clone(),
                        newline: line.newline,
                    })
                    .collect(),
            })
            .collect();
        Self {
            kind,
            old_path: self.new_path.clone(),
            new_path: self.old_path.clone(),
            old_mode: self.new_mode,
            new_mode: self.old_mode,
            hunks,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Patch {
    pub files: Vec<FilePatch>,
}

impl Patch {
    #[must_use]
    pub fn reversed(&self) -> Self {
        Self { files: self.files.iter().rev().map(FilePatch::reversed).collect() }
    }

    pub fn touched_paths(&self) -> Vec<&RelativePath> {
        let mut paths = Vec::new();
        for file in &self.files {
            paths.extend(file.old_path.iter());
            if file.new_path != file.old_path {
                paths.extend(file.new_path.iter());
            }
        }
        paths
    }
}

#[derive(Debug, Error)]
pub enum PatchError {
    #[error("line {line}: {reason}")]
    Parse { line: usize, reason: &'static str },
    #[error("{what} exceeds the limit of {limit}")]
    LimitExceeded { what: &'static str, limit: u64 },
    #[error("{what} is not supported")]
    Unsupported { what: &'static str },
    #[error("line {line}: the path is not allowed: {source}")]
    BadPath {
        line: usize,
        #[source]
        source: PathError,
    },
    #[error("{path} is touched more than once")]
    DuplicatePath { path: String },
    #[error("{path} does not exist")]
    Missing { path: String },
    #[error("{path} already exists")]
    Exists { path: String },
    #[error("{path} is not a regular file")]
    NotRegular { path: String },
    #[error("{path}: hunk {hunk} does not apply: {reason}")]
    Mismatch { path: String, hunk: usize, reason: &'static str },
    #[error("{path} is binary, only text patches are supported")]
    Binary { path: String },
    #[error("{path} could not be restored after a failure, the workspace needs a manual check")]
    RollbackFailed { path: String },
    #[error(transparent)]
    Root(#[from] RootError),
    #[error(transparent)]
    Git(#[from] GitError),
}
