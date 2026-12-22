use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use similar::{Algorithm, DiffOp, capture_diff_slices, group_diff_ops};

use super::types::{MAX_CONTEXT, PatchError, PatchLimits};
use crate::git::{EntryType, ObjectId, ObjectKind, Repository};
use crate::path::RelativePath;
use crate::root::{EntryKind, RootError, WalkLimits, WorkspaceRoot};

const BINARY_PROBE_BYTES: usize = 8000;
const WORKSPACE_ENTRY_LIMIT: usize = 200_000;
const EMPTY_ID: &str = "0000000";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileContent {
    pub bytes: Vec<u8>,
    pub executable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChange {
    pub path: RelativePath,
    pub old: Option<FileContent>,
    pub new: Option<FileContent>,
}

type Item<'a> = (&'a [u8], bool);

fn items(content: &[u8]) -> Vec<Item<'_>> {
    if content.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<Item<'_>> =
        content.split(|byte| *byte == b'\n').map(|text| (text, true)).collect();
    if lines.last().is_some_and(|last| last.0.is_empty()) {
        lines.pop();
    } else if let Some(last) = lines.last_mut() {
        last.1 = false;
    }
    lines
}

fn quote(path: &RelativePath) -> String {
    let text = path.as_str();
    if !text
        .chars()
        .any(|character| character == '"' || character == '\\' || character.is_control())
    {
        return text.to_owned();
    }
    let mut quoted = String::from("\"");
    for byte in text.bytes() {
        match byte {
            b'"' => quoted.push_str("\\\""),
            b'\\' => quoted.push_str("\\\\"),
            0x20..=0x7e | 0x80..=0xff => quoted.push(char::from(byte)),
            other => {
                let _ = write!(quoted, "\\{other:03o}");
            }
        }
    }
    quoted.push('"');
    quoted
}

fn short(content: Option<&FileContent>) -> String {
    content.map_or_else(
        || EMPTY_ID.to_owned(),
        |content| ObjectId::hash_object(ObjectKind::Blob, &content.bytes).short(),
    )
}

fn mode_text(executable: bool) -> &'static str {
    if executable { "100755" } else { "100644" }
}

fn range_text(begin: usize, length: usize) -> String {
    let start = if length == 0 { begin } else { begin + 1 };
    if length == 1 { start.to_string() } else { format!("{start},{length}") }
}

fn is_binary(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(BINARY_PROBE_BYTES)].contains(&0)
}

fn push_line(output: &mut Vec<u8>, prefix: u8, item: Item<'_>) {
    output.push(prefix);
    output.extend_from_slice(item.0);
    output.push(b'\n');
    if !item.1 {
        output.extend_from_slice(b"\\ No newline at end of file\n");
    }
}

fn push_hunks(output: &mut Vec<u8>, old: &[Item<'_>], new: &[Item<'_>], context: usize) {
    let operations = capture_diff_slices(Algorithm::Myers, old, new);
    for group in group_diff_ops(operations, context) {
        let (Some(first), Some(last)) = (group.first(), group.last()) else {
            continue;
        };
        let old_begin = first.old_range().start;
        let new_begin = first.new_range().start;
        let old_length = last.old_range().end - old_begin;
        let new_length = last.new_range().end - new_begin;
        output.extend_from_slice(
            format!(
                "@@ -{} +{} @@\n",
                range_text(old_begin, old_length),
                range_text(new_begin, new_length)
            )
            .as_bytes(),
        );
        for operation in group {
            match operation {
                DiffOp::Equal { old_index, len, .. } => {
                    for item in &old[old_index..old_index + len] {
                        push_line(output, b' ', *item);
                    }
                }
                DiffOp::Delete { old_index, old_len, .. } => {
                    for item in &old[old_index..old_index + old_len] {
                        push_line(output, b'-', *item);
                    }
                }
                DiffOp::Insert { new_index, new_len, .. } => {
                    for item in &new[new_index..new_index + new_len] {
                        push_line(output, b'+', *item);
                    }
                }
                DiffOp::Replace { old_index, old_len, new_index, new_len } => {
                    for item in &old[old_index..old_index + old_len] {
                        push_line(output, b'-', *item);
                    }
                    for item in &new[new_index..new_index + new_len] {
                        push_line(output, b'+', *item);
                    }
                }
            }
        }
    }
}

fn push_file(
    output: &mut Vec<u8>,
    change: &FileChange,
    context: usize,
    limits: &PatchLimits,
) -> Result<(), PatchError> {
    let (old, new) = (change.old.as_ref(), change.new.as_ref());
    if old == new {
        return Ok(());
    }
    let path = quote(&change.path);
    for content in [old, new].into_iter().flatten() {
        if is_binary(&content.bytes) {
            return Err(PatchError::Binary { path: change.path.to_string() });
        }
        if content.bytes.len() as u64 > limits.max_file_bytes {
            return Err(PatchError::LimitExceeded {
                what: "bytes in a diffed file",
                limit: limits.max_file_bytes,
            });
        }
    }
    let mut header = format!("diff --git a/{path} b/{path}\n");
    match (old, new) {
        (None, Some(new)) => {
            let _ = writeln!(header, "new file mode {}", mode_text(new.executable));
            let _ = writeln!(header, "index {EMPTY_ID}..{}", short(Some(new)));
        }
        (Some(old), None) => {
            let _ = writeln!(header, "deleted file mode {}", mode_text(old.executable));
            let _ = writeln!(header, "index {}..{EMPTY_ID}", short(Some(old)));
        }
        (Some(old), Some(new)) => {
            if old.executable != new.executable {
                let _ = writeln!(header, "old mode {}", mode_text(old.executable));
                let _ = writeln!(header, "new mode {}", mode_text(new.executable));
            }
            if old.bytes != new.bytes {
                let mode = if old.executable == new.executable {
                    format!(" {}", mode_text(new.executable))
                } else {
                    String::new()
                };
                let _ = writeln!(header, "index {}..{}{mode}", short(Some(old)), short(Some(new)));
            }
        }
        (None, None) => return Ok(()),
    }
    output.extend_from_slice(header.as_bytes());
    let empty = Vec::new();
    let old_bytes = old.map_or(&empty, |content| &content.bytes);
    let new_bytes = new.map_or(&empty, |content| &content.bytes);
    if old_bytes == new_bytes {
        return Ok(());
    }
    let old_name = if old.is_some() { format!("a/{path}") } else { "/dev/null".to_owned() };
    let new_name = if new.is_some() { format!("b/{path}") } else { "/dev/null".to_owned() };
    output.extend_from_slice(format!("--- {old_name}\n+++ {new_name}\n").as_bytes());
    push_hunks(output, &items(old_bytes), &items(new_bytes), context.min(MAX_CONTEXT));
    Ok(())
}

pub fn generate_patch(
    changes: &[FileChange],
    context: usize,
    limits: &PatchLimits,
) -> Result<Vec<u8>, PatchError> {
    if changes.len() > limits.max_files {
        return Err(PatchError::LimitExceeded {
            what: "files in a patch",
            limit: limits.max_files as u64,
        });
    }
    let mut ordered: Vec<&FileChange> = changes.iter().collect();
    ordered.sort_by(|left, right| left.path.cmp(&right.path));
    let mut output = Vec::new();
    for change in ordered {
        push_file(&mut output, change, context, limits)?;
        if output.len() > limits.max_patch_bytes {
            return Err(PatchError::LimitExceeded {
                what: "patch size",
                limit: limits.max_patch_bytes as u64,
            });
        }
    }
    Ok(output)
}

fn read_workspace_file(
    root: &WorkspaceRoot,
    path: &RelativePath,
    limits: &PatchLimits,
) -> Result<Vec<u8>, PatchError> {
    root.read_file(path, limits.max_file_bytes).map_err(|error| match error {
        RootError::TooLarge { .. } => PatchError::LimitExceeded {
            what: "bytes in a diffed file",
            limit: limits.max_file_bytes,
        },
        other => other.into(),
    })
}

pub fn diff_workspace(
    repository: &Repository,
    base_tree: &ObjectId,
    root: &WorkspaceRoot,
    context: usize,
    limits: &PatchLimits,
) -> Result<Vec<u8>, PatchError> {
    let listing = repository.list_tree(base_tree, None, WORKSPACE_ENTRY_LIMIT)?;
    if listing.truncated {
        return Err(PatchError::LimitExceeded {
            what: "files in the base tree",
            limit: WORKSPACE_ENTRY_LIMIT as u64,
        });
    }
    let base: BTreeMap<RelativePath, (EntryType, ObjectId)> = listing
        .files
        .into_iter()
        .map(|file| {
            let kind = file.entry_type();
            (file.path, (kind, file.id))
        })
        .collect();
    let walk = root.walk_skipping(
        None,
        WalkLimits { max_entries: WORKSPACE_ENTRY_LIMIT, max_depth: 64 },
        &|name| name == ".git",
    )?;
    if walk.truncated {
        return Err(PatchError::LimitExceeded {
            what: "files in the workspace",
            limit: WORKSPACE_ENTRY_LIMIT as u64,
        });
    }
    let mut present: BTreeSet<RelativePath> = BTreeSet::new();
    let mut changes: Vec<FileChange> = Vec::new();
    for entry in walk.entries {
        match entry.metadata.kind {
            EntryKind::Directory => {}
            EntryKind::Other => {
                return Err(PatchError::Unsupported { what: "special files in the workspace" });
            }
            EntryKind::Symlink => {
                let target = root.read_link(&entry.path)?;
                let id = ObjectId::hash_object(ObjectKind::Blob, target.as_bytes());
                match base.get(&entry.path) {
                    Some((EntryType::Symlink, base_id)) if *base_id == id => {
                        present.insert(entry.path);
                    }
                    _ => {
                        return Err(PatchError::Unsupported {
                            what: "new or changed symbolic links",
                        });
                    }
                }
            }
            EntryKind::File => {
                let bytes = read_workspace_file(root, &entry.path, limits)?;
                let executable = entry.metadata.is_executable();
                let id = ObjectId::hash_object(ObjectKind::Blob, &bytes);
                let new = FileContent { bytes, executable };
                match base.get(&entry.path) {
                    None => changes.push(FileChange {
                        path: entry.path.clone(),
                        old: None,
                        new: Some(new),
                    }),
                    Some((EntryType::File { executable: was }, base_id)) => {
                        if *base_id != id || *was != executable {
                            let old = repository.blob(base_id, limits.max_file_bytes)?;
                            changes.push(FileChange {
                                path: entry.path.clone(),
                                old: Some(FileContent {
                                    bytes: old.data.clone(),
                                    executable: *was,
                                }),
                                new: Some(new),
                            });
                        }
                    }
                    Some(_) => {
                        return Err(PatchError::Unsupported {
                            what: "replacing a link or a submodule with a file",
                        });
                    }
                }
                present.insert(entry.path);
            }
        }
    }
    for (path, (kind, id)) in &base {
        if present.contains(path) {
            continue;
        }
        if let EntryType::File { executable } = kind {
            let old = repository.blob(id, limits.max_file_bytes)?;
            changes.push(FileChange {
                path: path.clone(),
                old: Some(FileContent { bytes: old.data.clone(), executable: *executable }),
                new: None,
            });
        }
    }
    generate_patch(&changes, context, limits)
}
