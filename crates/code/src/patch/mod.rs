mod apply;
mod generate;
mod parse;
mod types;

pub use apply::{AppliedFile, ApplyAction, ApplyOptions, ApplyReport, apply_patch};
pub use generate::{FileChange, FileContent, diff_workspace, generate_patch};
pub use parse::parse_patch;
pub use types::{
    FileKind, FilePatch, Hunk, HunkLine, LineOp, MAX_CONTEXT, Patch, PatchError, PatchLimits,
};

#[cfg(test)]
mod tests;
