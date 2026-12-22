use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use sha2::{Digest as _, Sha256};
use sysora_code::{
    EntryKind, FileChange, FileContent, LineOp, PatchError, PatchLimits, RelativePath, WalkLimits,
    WorkspaceRoot, generate_patch, parse_patch,
};

use crate::copy::CopyLimits;
use crate::error::CoderError;
use crate::util::hex;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChangedFile {
    pub path: String,
    pub change: ChangeKind,
    pub mode_changed: bool,
    pub added_lines: usize,
    pub removed_lines: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TreeDiff {
    #[serde(skip)]
    pub patch: Vec<u8>,
    pub digest: String,
    pub files: Vec<ChangedFile>,
    pub unsupported: Vec<String>,
}

impl TreeDiff {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.unsupported.is_empty()
    }

    pub fn short(&self) -> &str {
        self.digest.get(..16).unwrap_or(&self.digest)
    }

    pub fn reference(&self) -> String {
        format!("diff:{}", self.short())
    }

    pub fn patch_text(&self) -> String {
        String::from_utf8_lossy(&self.patch).into_owned()
    }

    pub fn added_lines(&self) -> usize {
        self.files.iter().map(|file| file.added_lines).sum()
    }

    pub fn removed_lines(&self) -> usize {
        self.files.iter().map(|file| file.removed_lines).sum()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Entry {
    kind: EntryKind,
    size: u64,
    executable: bool,
}

fn listing(
    root: &WorkspaceRoot,
    limits: &CopyLimits,
) -> Result<BTreeMap<RelativePath, Entry>, CoderError> {
    let walk = root.walk_skipping(
        None,
        WalkLimits { max_entries: limits.max_files.saturating_mul(2), max_depth: 64 },
        &|name| name == ".git",
    )?;
    if walk.truncated {
        return Err(CoderError::LimitExceeded {
            what: "the number of entries in a diffed tree",
            limit: limits.max_files as u64,
        });
    }
    Ok(walk
        .entries
        .into_iter()
        .filter(|entry| entry.metadata.kind != EntryKind::Directory)
        .map(|entry| {
            (
                entry.path,
                Entry {
                    kind: entry.metadata.kind,
                    size: entry.metadata.size,
                    executable: entry.metadata.is_executable(),
                },
            )
        })
        .collect())
}

fn content(
    root: &WorkspaceRoot,
    path: &RelativePath,
    entry: Entry,
    limits: &PatchLimits,
) -> Result<FileContent, CoderError> {
    let bytes = root.read_file(path, limits.max_file_bytes).map_err(|error| match error {
        sysora_code::RootError::TooLarge { .. } => CoderError::LimitExceeded {
            what: "the size of a diffed file",
            limit: limits.max_file_bytes,
        },
        other => other.into(),
    })?;
    Ok(FileContent { bytes, executable: entry.executable })
}

fn is_binary(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(8000)].contains(&0)
}

struct Collected {
    changes: Vec<FileChange>,
    unsupported: Vec<String>,
}

fn same_link(
    base: &WorkspaceRoot,
    edited: &WorkspaceRoot,
    path: &RelativePath,
) -> Result<bool, CoderError> {
    Ok(base.read_link(path)? == edited.read_link(path)?)
}

fn collect(
    base: &WorkspaceRoot,
    edited: &WorkspaceRoot,
    limits: &PatchLimits,
    copy: &CopyLimits,
) -> Result<Collected, CoderError> {
    let before = listing(base, copy)?;
    let after = listing(edited, copy)?;
    let paths: BTreeSet<&RelativePath> = before.keys().chain(after.keys()).collect();
    let mut changes = Vec::new();
    let mut unsupported = Vec::new();
    for path in paths {
        match (before.get(path).copied(), after.get(path).copied()) {
            (Some(old), Some(new))
                if old.kind == EntryKind::File && new.kind == EntryKind::File =>
            {
                if old.size == new.size && old.executable == new.executable {
                    let left = content(base, path, old, limits)?;
                    let right = content(edited, path, new, limits)?;
                    if left == right {
                        continue;
                    }
                    changes.push(FileChange {
                        path: path.clone(),
                        old: Some(left),
                        new: Some(right),
                    });
                } else {
                    changes.push(FileChange {
                        path: path.clone(),
                        old: Some(content(base, path, old, limits)?),
                        new: Some(content(edited, path, new, limits)?),
                    });
                }
            }
            (Some(old), Some(new))
                if old.kind == EntryKind::Symlink && new.kind == EntryKind::Symlink =>
            {
                if !same_link(base, edited, path)? {
                    unsupported.push(format!("{path}: a symbolic link changed"));
                }
            }
            (Some(old), None) if old.kind == EntryKind::File => changes.push(FileChange {
                path: path.clone(),
                old: Some(content(base, path, old, limits)?),
                new: None,
            }),
            (None, Some(new)) if new.kind == EntryKind::File => changes.push(FileChange {
                path: path.clone(),
                old: None,
                new: Some(content(edited, path, new, limits)?),
            }),
            (None, Some(_)) => {
                unsupported.push(format!("{path}: a link or special file was added"));
            }
            (Some(_), None) => {
                unsupported.push(format!("{path}: a link or special file was removed"));
            }
            (Some(_), Some(_)) => {
                unsupported.push(format!("{path}: the type of the entry changed"));
            }
            (None, None) => {}
        }
    }
    Ok(Collected { changes, unsupported })
}

pub fn diff_trees(
    base: &WorkspaceRoot,
    edited: &WorkspaceRoot,
    limits: &PatchLimits,
    copy: &CopyLimits,
) -> Result<TreeDiff, CoderError> {
    let Collected { changes, mut unsupported } = collect(base, edited, limits, copy)?;
    let mut text_changes = Vec::new();
    for change in changes {
        let binary = [change.old.as_ref(), change.new.as_ref()]
            .into_iter()
            .flatten()
            .any(|content| is_binary(&content.bytes));
        if binary {
            unsupported.push(format!("{}: a binary file changed", change.path));
        } else {
            text_changes.push(change);
        }
    }
    let patch = generate_patch(&text_changes, 3, limits).map_err(|error| match error {
        PatchError::LimitExceeded { what, limit } => CoderError::LimitExceeded { what, limit },
        other => other.into(),
    })?;
    let parsed = if patch.is_empty() { None } else { Some(parse_patch(&patch, limits)?) };
    let mut files = Vec::new();
    for change in &text_changes {
        let kind = match (&change.old, &change.new) {
            (None, _) => ChangeKind::Added,
            (_, None) => ChangeKind::Deleted,
            _ => ChangeKind::Modified,
        };
        let mode_changed = matches!((&change.old, &change.new), (Some(old), Some(new)) if old.executable != new.executable);
        let (mut added, mut removed) = (0, 0);
        if let Some(found) = &parsed
            && let Some(file) = found.files.iter().find(|file| file.target() == Some(&change.path))
        {
            for hunk in &file.hunks {
                for line in &hunk.lines {
                    match line.op {
                        LineOp::Add => added += 1,
                        LineOp::Remove => removed += 1,
                        LineOp::Context => {}
                    }
                }
            }
        }
        files.push(ChangedFile {
            path: change.path.to_string(),
            change: kind,
            mode_changed,
            added_lines: added,
            removed_lines: removed,
        });
    }
    let digest = hex(&Sha256::digest(&patch));
    Ok(TreeDiff { patch, digest, files, unsupported })
}

#[cfg(test)]
mod tests {
    use sysora_code::{PatchLimits, RelativePath, WorkspaceRoot, WriteMode};

    use super::{ChangeKind, diff_trees};
    use crate::copy::{CopyLimits, copy_tree};

    fn rel(text: &str) -> RelativePath {
        RelativePath::parse(text).unwrap()
    }

    fn pair() -> (tempfile::TempDir, WorkspaceRoot, WorkspaceRoot) {
        let directory = tempfile::tempdir().unwrap();
        let base = WorkspaceRoot::create(&directory.path().join("base")).unwrap();
        base.write_file(&rel("src/a.txt"), b"one\ntwo\nthree\n", false, WriteMode::CreateNew)
            .unwrap();
        base.write_file(&rel("src/b.txt"), b"keep\n", false, WriteMode::CreateNew).unwrap();
        base.write_file(&rel("old.txt"), b"gone\n", false, WriteMode::CreateNew).unwrap();
        base.write_file(&rel("run.sh"), b"echo\n", false, WriteMode::CreateNew).unwrap();
        base.symlink(&rel("link"), "src/a.txt").unwrap();
        let edited = WorkspaceRoot::create(&directory.path().join("edited")).unwrap();
        copy_tree(&base, &edited, &|name| name == ".git", &CopyLimits::default()).unwrap();
        (directory, base, edited)
    }

    #[test]
    fn identical_trees_have_an_empty_diff() {
        let (_guard, base, edited) = pair();
        let diff =
            diff_trees(&base, &edited, &PatchLimits::default(), &CopyLimits::default()).unwrap();
        assert!(diff.is_empty());
        assert_eq!(diff.patch.len(), 0);
    }

    #[test]
    fn additions_edits_deletions_and_mode_changes_are_listed_with_line_counts() {
        let (_guard, base, edited) = pair();
        edited
            .write_file(&rel("src/a.txt"), b"one\n2\nthree\nfour\n", false, WriteMode::Replace)
            .unwrap();
        edited.write_file(&rel("new/c.txt"), b"fresh\n", false, WriteMode::CreateNew).unwrap();
        edited.remove_file(&rel("old.txt")).unwrap();
        edited.write_file(&rel("run.sh"), b"echo\n", true, WriteMode::Replace).unwrap();
        let diff =
            diff_trees(&base, &edited, &PatchLimits::default(), &CopyLimits::default()).unwrap();
        let by_path = |path: &str| diff.files.iter().find(|file| file.path == path).unwrap();
        assert_eq!(by_path("src/a.txt").change, ChangeKind::Modified);
        assert_eq!((by_path("src/a.txt").added_lines, by_path("src/a.txt").removed_lines), (2, 1));
        assert_eq!(by_path("new/c.txt").change, ChangeKind::Added);
        assert_eq!(by_path("old.txt").change, ChangeKind::Deleted);
        assert!(by_path("run.sh").mode_changed);
        assert_eq!(diff.files.len(), 4);
        let text = diff.patch_text();
        assert!(text.contains("--- a/src/a.txt"));
        assert!(text.contains("new file mode"));
        assert_eq!(diff.digest.len(), 64);
        let again =
            diff_trees(&base, &edited, &PatchLimits::default(), &CopyLimits::default()).unwrap();
        assert_eq!(diff.digest, again.digest);
    }

    #[test]
    fn binary_files_and_link_changes_are_reported_as_unsupported() {
        let (_guard, base, edited) = pair();
        edited.write_file(&rel("blob.bin"), &[0, 1, 2, 3], false, WriteMode::CreateNew).unwrap();
        edited.remove_file(&rel("link")).unwrap();
        edited.symlink(&rel("link"), "src/b.txt").unwrap();
        let diff =
            diff_trees(&base, &edited, &PatchLimits::default(), &CopyLimits::default()).unwrap();
        assert!(diff.unsupported.iter().any(|line| line.contains("blob.bin")));
        assert!(diff.unsupported.iter().any(|line| line.contains("link")));
        assert_eq!(diff.files.len(), 0);
    }

    #[test]
    fn the_generated_patch_applies_to_the_base_and_reproduces_the_edited_tree() {
        let (guard, base, edited) = pair();
        edited
            .write_file(&rel("src/a.txt"), b"one\ntwo changed\nthree\n", false, WriteMode::Replace)
            .unwrap();
        edited.write_file(&rel("new/c.txt"), b"fresh\n", false, WriteMode::CreateNew).unwrap();
        let limits = PatchLimits::default();
        let diff = diff_trees(&base, &edited, &limits, &CopyLimits::default()).unwrap();
        let again = WorkspaceRoot::create(&guard.path().join("again")).unwrap();
        copy_tree(&base, &again, &|name| name == ".git", &CopyLimits::default()).unwrap();
        let patch = sysora_code::parse_patch(&diff.patch, &limits).unwrap();
        sysora_code::apply_patch(
            &patch,
            &again,
            &sysora_code::ApplyOptions { dry_run: false, reverse: false, max_offset: 0, limits },
        )
        .unwrap();
        let after =
            diff_trees(&edited, &again, &PatchLimits::default(), &CopyLimits::default()).unwrap();
        assert!(after.is_empty(), "{after:?}");
    }
}
