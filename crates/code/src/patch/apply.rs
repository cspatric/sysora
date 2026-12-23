use std::collections::HashSet;

use serde::Serialize;

use super::types::{FileKind, FilePatch, Hunk, LineOp, Patch, PatchError, PatchLimits};
use crate::path::RelativePath;
use crate::root::{EntryKind, RootError, WorkspaceRoot, WriteMode};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ApplyOptions {
    pub dry_run: bool,
    pub reverse: bool,
    pub max_offset: usize,
    pub limits: PatchLimits,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ApplyAction {
    Created,
    Modified,
    Deleted,
    Renamed { from: RelativePath },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AppliedFile {
    pub path: RelativePath,
    #[serde(flatten)]
    pub action: ApplyAction,
    pub hunks: usize,
    pub offsets: Vec<isize>,
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ApplyReport {
    pub dry_run: bool,
    pub reversed: bool,
    pub files: Vec<AppliedFile>,
}

enum Step {
    Write { path: RelativePath, content: Vec<u8>, executable: bool, mode: WriteMode },
    Remove { path: RelativePath },
}

enum Undo {
    Remove(RelativePath),
    Restore { path: RelativePath, content: Vec<u8>, executable: bool, mode: WriteMode },
}

struct Line<'a> {
    text: &'a [u8],
    newline: bool,
}

fn split_lines(content: &[u8]) -> Vec<Line<'_>> {
    if content.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<Line<'_>> =
        content.split(|byte| *byte == b'\n').map(|text| Line { text, newline: true }).collect();
    if lines.last().is_some_and(|last| last.text.is_empty()) {
        lines.pop();
    } else if let Some(last) = lines.last_mut() {
        last.newline = false;
    }
    lines
}

fn hunk_begin(hunk: &Hunk) -> usize {
    if hunk.old_len == 0 { hunk.old_start } else { hunk.old_start.saturating_sub(1) }
}

fn matches_at(lines: &[Line<'_>], position: usize, hunk: &Hunk) -> bool {
    let expected = hunk.lines.iter().filter(|line| line.op != LineOp::Add);
    for (index, line) in (position..).zip(expected) {
        let Some(candidate) = lines.get(index) else {
            return false;
        };
        if candidate.text != line.text.as_slice() || candidate.newline != line.newline {
            return false;
        }
    }
    true
}

fn locate(
    lines: &[Line<'_>],
    hunk: &Hunk,
    floor: usize,
    max_offset: usize,
) -> Option<(usize, isize)> {
    let begin = hunk_begin(hunk);
    for distance in 0..=max_offset {
        let forward = begin.checked_add(distance);
        let backward = begin.checked_sub(distance);
        let candidates = [(forward, 1_isize), (backward.filter(|_| distance > 0), -1_isize)];
        for (candidate, sign) in candidates {
            let Some(position) = candidate else {
                continue;
            };
            if position < floor || position > lines.len() {
                continue;
            }
            if matches_at(lines, position, hunk) {
                let offset = isize::try_from(distance).ok()? * sign;
                return Some((position, offset));
            }
        }
    }
    None
}

fn apply_hunks(
    path: &RelativePath,
    old: &[u8],
    hunks: &[Hunk],
    options: &ApplyOptions,
) -> Result<(Vec<u8>, Vec<isize>), PatchError> {
    let lines = split_lines(old);
    let mut output: Vec<(&[u8], bool)> = Vec::with_capacity(lines.len());
    let mut offsets = Vec::with_capacity(hunks.len());
    let mut cursor = 0_usize;
    for (number, hunk) in hunks.iter().enumerate() {
        let mismatch =
            |reason| PatchError::Mismatch { path: path.to_string(), hunk: number + 1, reason };
        let (position, offset) = locate(&lines, hunk, cursor, options.max_offset)
            .ok_or_else(|| mismatch("the context or removed lines do not match the file"))?;
        output.extend(lines[cursor..position].iter().map(|line| (line.text, line.newline)));
        let mut consumed = 0;
        for line in &hunk.lines {
            match line.op {
                LineOp::Context | LineOp::Add => output.push((line.text.as_slice(), line.newline)),
                LineOp::Remove => {}
            }
            if line.op != LineOp::Add {
                consumed += 1;
            }
        }
        cursor = position + consumed;
        offsets.push(offset);
    }
    output.extend(lines[cursor.min(lines.len())..].iter().map(|line| (line.text, line.newline)));
    let mut content = Vec::new();
    let last = output.len().saturating_sub(1);
    for (index, (text, newline)) in output.iter().enumerate() {
        if !newline && index != last {
            return Err(PatchError::Mismatch {
                path: path.to_string(),
                hunk: hunks.len(),
                reason: "a line without a newline would end up inside the file",
            });
        }
        content.extend_from_slice(text);
        if *newline {
            content.push(b'\n');
        }
        if content.len() as u64 > options.limits.max_file_bytes {
            return Err(PatchError::LimitExceeded {
                what: "bytes in a patched file",
                limit: options.limits.max_file_bytes,
            });
        }
    }
    Ok((content, offsets))
}

fn check_distinct(patch: &Patch) -> Result<(), PatchError> {
    let mut seen: HashSet<String> = HashSet::new();
    for path in patch.touched_paths() {
        if !seen.insert(path.collision_key()) {
            return Err(PatchError::DuplicatePath { path: path.to_string() });
        }
    }
    Ok(())
}

struct Current {
    content: Vec<u8>,
    executable: bool,
}

fn read_regular(
    root: &WorkspaceRoot,
    path: &RelativePath,
    limits: &PatchLimits,
) -> Result<Current, PatchError> {
    let missing = || PatchError::Missing { path: path.to_string() };
    let metadata = root.metadata(path).map_err(PatchError::from)?.ok_or_else(missing)?;
    if metadata.kind != EntryKind::File {
        return Err(PatchError::NotRegular { path: path.to_string() });
    }
    match root.read_file(path, limits.max_file_bytes) {
        Ok(content) => Ok(Current { content, executable: metadata.is_executable() }),
        Err(RootError::NotFound { .. } | RootError::NotDirectory { .. }) => Err(missing()),
        Err(RootError::Symlink { .. } | RootError::NotRegular { .. }) => {
            Err(PatchError::NotRegular { path: path.to_string() })
        }
        Err(RootError::TooLarge { .. }) => Err(PatchError::LimitExceeded {
            what: "bytes in a patched file",
            limit: limits.max_file_bytes,
        }),
        Err(other) => Err(other.into()),
    }
}

fn is_executable(mode: Option<u32>, fallback: bool) -> bool {
    mode.map_or(fallback, |mode| mode & 0o111 != 0)
}

#[derive(Default)]
struct Plan {
    steps: Vec<Step>,
    undo: Vec<Undo>,
    files: Vec<AppliedFile>,
    total: u64,
}

impl Plan {
    fn charge(&mut self, bytes: usize, limits: &PatchLimits) -> Result<(), PatchError> {
        self.total = self.total.saturating_add(bytes as u64);
        if self.total > limits.max_total_bytes {
            return Err(PatchError::LimitExceeded {
                what: "bytes written by a patch",
                limit: limits.max_total_bytes,
            });
        }
        Ok(())
    }

    fn file(
        &mut self,
        file: &FilePatch,
        root: &WorkspaceRoot,
        options: &ApplyOptions,
    ) -> Result<(), PatchError> {
        match file.kind {
            FileKind::Create => self.create(file, root, options),
            FileKind::Modify => self.modify(file, root, options),
            FileKind::Delete => self.delete(file, root, options),
            FileKind::Rename => self.rename(file, root, options),
        }
    }

    fn create(
        &mut self,
        file: &FilePatch,
        root: &WorkspaceRoot,
        options: &ApplyOptions,
    ) -> Result<(), PatchError> {
        let path = required(file.new_path.as_ref())?;
        if root.metadata(&path)?.is_some() {
            return Err(PatchError::Exists { path: path.to_string() });
        }
        let (content, offsets) = apply_hunks(&path, &[], &file.hunks, options)?;
        self.charge(content.len(), &options.limits)?;
        let executable = is_executable(file.new_mode, false);
        self.files.push(report(&path, ApplyAction::Created, file, offsets, content.len()));
        self.undo.push(Undo::Remove(path.clone()));
        self.steps.push(Step::Write { path, content, executable, mode: WriteMode::CreateNew });
        Ok(())
    }

    fn modify(
        &mut self,
        file: &FilePatch,
        root: &WorkspaceRoot,
        options: &ApplyOptions,
    ) -> Result<(), PatchError> {
        let path = required(file.new_path.as_ref())?;
        let current = read_regular(root, &path, &options.limits)?;
        let (content, offsets) = apply_hunks(&path, &current.content, &file.hunks, options)?;
        let executable = is_executable(file.new_mode, current.executable);
        self.charge(content.len(), &options.limits)?;
        self.files.push(report(&path, ApplyAction::Modified, file, offsets, content.len()));
        if content != current.content || executable != current.executable {
            self.undo.push(Undo::Restore {
                path: path.clone(),
                content: current.content,
                executable: current.executable,
                mode: WriteMode::Replace,
            });
            self.steps.push(Step::Write { path, content, executable, mode: WriteMode::Replace });
        }
        Ok(())
    }

    fn delete(
        &mut self,
        file: &FilePatch,
        root: &WorkspaceRoot,
        options: &ApplyOptions,
    ) -> Result<(), PatchError> {
        let path = required(file.old_path.as_ref())?;
        let current = read_regular(root, &path, &options.limits)?;
        let (remaining, offsets) = apply_hunks(&path, &current.content, &file.hunks, options)?;
        if !remaining.is_empty() {
            return Err(PatchError::Mismatch {
                path: path.to_string(),
                hunk: file.hunks.len(),
                reason: "the file has content the patch does not remove",
            });
        }
        self.files.push(report(&path, ApplyAction::Deleted, file, offsets, 0));
        self.undo.push(Undo::Restore {
            path: path.clone(),
            content: current.content,
            executable: current.executable,
            mode: WriteMode::CreateNew,
        });
        self.steps.push(Step::Remove { path });
        Ok(())
    }

    fn rename(
        &mut self,
        file: &FilePatch,
        root: &WorkspaceRoot,
        options: &ApplyOptions,
    ) -> Result<(), PatchError> {
        let from = required(file.old_path.as_ref())?;
        let to = required(file.new_path.as_ref())?;
        let current = read_regular(root, &from, &options.limits)?;
        if root.metadata(&to)?.is_some() {
            return Err(PatchError::Exists { path: to.to_string() });
        }
        let (content, offsets) = apply_hunks(&from, &current.content, &file.hunks, options)?;
        let executable = is_executable(file.new_mode, current.executable);
        self.charge(content.len(), &options.limits)?;
        let action = ApplyAction::Renamed { from: from.clone() };
        self.files.push(report(&to, action, file, offsets, content.len()));
        self.undo.push(Undo::Remove(to.clone()));
        self.steps.push(Step::Write { path: to, content, executable, mode: WriteMode::CreateNew });
        self.undo.push(Undo::Restore {
            path: from.clone(),
            content: current.content,
            executable: current.executable,
            mode: WriteMode::CreateNew,
        });
        self.steps.push(Step::Remove { path: from });
        Ok(())
    }
}

fn required(path: Option<&RelativePath>) -> Result<RelativePath, PatchError> {
    path.cloned().ok_or(PatchError::Unsupported { what: "a patch without a path" })
}

fn report(
    path: &RelativePath,
    action: ApplyAction,
    file: &FilePatch,
    offsets: Vec<isize>,
    bytes: usize,
) -> AppliedFile {
    AppliedFile {
        path: path.clone(),
        action,
        hunks: file.hunks.len(),
        offsets,
        bytes: bytes as u64,
    }
}

fn run_step(step: &Step, root: &WorkspaceRoot) -> Result<(), RootError> {
    match step {
        Step::Write { path, content, executable, mode } => {
            root.write_file(path, content, *executable, *mode)
        }
        Step::Remove { path } => {
            root.remove_file(path)?;
            root.remove_empty_directories_above(path)
        }
    }
}

fn run_undo(undo: &Undo, root: &WorkspaceRoot) -> Result<(), RootError> {
    match undo {
        Undo::Remove(path) => {
            root.remove_file(path)?;
            root.remove_empty_directories_above(path)
        }
        Undo::Restore { path, content, executable, mode } => {
            root.write_file(path, content, *executable, *mode)
        }
    }
}

fn execute(plan: &Plan, root: &WorkspaceRoot, fail_at: Option<usize>) -> Result<(), PatchError> {
    for (index, step) in plan.steps.iter().enumerate() {
        let outcome = if fail_at == Some(index) {
            Err(RootError::Io {
                path: "injected".to_owned(),
                source: std::io::Error::other("injected failure"),
            })
        } else {
            run_step(step, root)
        };
        if let Err(error) = outcome {
            for undo in plan.undo[..index].iter().rev() {
                if run_undo(undo, root).is_err() {
                    let path = match undo {
                        Undo::Remove(path) | Undo::Restore { path, .. } => path.to_string(),
                    };
                    return Err(PatchError::RollbackFailed { path });
                }
            }
            return Err(error.into());
        }
    }
    Ok(())
}

pub fn apply_patch(
    patch: &Patch,
    root: &WorkspaceRoot,
    options: &ApplyOptions,
) -> Result<ApplyReport, PatchError> {
    apply_internal(patch, root, options, None)
}

fn apply_internal(
    patch: &Patch,
    root: &WorkspaceRoot,
    options: &ApplyOptions,
    fail_at: Option<usize>,
) -> Result<ApplyReport, PatchError> {
    if patch.files.len() > options.limits.max_files {
        return Err(PatchError::LimitExceeded {
            what: "files in a patch",
            limit: options.limits.max_files as u64,
        });
    }
    let reversed;
    let patch = if options.reverse {
        reversed = patch.reversed();
        &reversed
    } else {
        patch
    };
    check_distinct(patch)?;
    let mut plan = Plan::default();
    for file in &patch.files {
        plan.file(file, root, options)?;
    }
    if !options.dry_run {
        execute(&plan, root, fail_at)?;
    }
    Ok(ApplyReport { dry_run: options.dry_run, reversed: options.reverse, files: plan.files })
}

#[cfg(test)]
pub(super) fn apply_with_failure(
    patch: &Patch,
    root: &WorkspaceRoot,
    options: &ApplyOptions,
    fail_at: usize,
) -> Result<ApplyReport, PatchError> {
    apply_internal(patch, root, options, Some(fail_at))
}
