use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Serialize;

use super::error::GitError;
use super::id::{ObjectId, ObjectKind};
use super::object::{EntryType, TreeEntry};
use super::repo::Repository;
use crate::path::RelativePath;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TreeFile {
    pub path: RelativePath,
    pub mode: u32,
    pub id: ObjectId,
}

impl TreeFile {
    pub fn entry_type(&self) -> EntryType {
        EntryType::from_mode(self.mode)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct TreeListing {
    pub files: Vec<TreeFile>,
    pub truncated: bool,
    pub skipped_names: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "change", rename_all = "snake_case")]
pub enum Change {
    Added {
        path: RelativePath,
        id: ObjectId,
        mode: u32,
    },
    Deleted {
        path: RelativePath,
        id: ObjectId,
        mode: u32,
    },
    Modified {
        path: RelativePath,
        old_id: ObjectId,
        new_id: ObjectId,
        old_mode: u32,
        new_mode: u32,
    },
    Renamed {
        from: RelativePath,
        to: RelativePath,
        id: ObjectId,
        old_mode: u32,
        new_mode: u32,
    },
}

impl Change {
    pub fn path(&self) -> &RelativePath {
        match self {
            Self::Added { path, .. } | Self::Deleted { path, .. } | Self::Modified { path, .. } => {
                path
            }
            Self::Renamed { to, .. } => to,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Added { .. } => "added",
            Self::Deleted { .. } => "deleted",
            Self::Modified { .. } => "modified",
            Self::Renamed { .. } => "renamed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffOptions {
    pub pathspec: Option<RelativePath>,
    pub detect_renames: bool,
    pub max_changes: usize,
}

impl Default for DiffOptions {
    fn default() -> Self {
        Self { pathspec: None, detect_renames: true, max_changes: 10_000 }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct DiffOutcome {
    pub changes: Vec<Change>,
    pub truncated: bool,
    pub skipped_names: usize,
}

struct Frame {
    base: Option<RelativePath>,
    entries: Vec<TreeEntry>,
    next: usize,
}

fn join_name(base: Option<&RelativePath>, name: &[u8]) -> Option<RelativePath> {
    let name = std::str::from_utf8(name).ok()?;
    match base {
        Some(base) => base.join(name).ok(),
        None => RelativePath::parse(name).ok(),
    }
}

fn is_content_entry(mode: u32) -> bool {
    matches!(EntryType::from_mode(mode), EntryType::File { .. } | EntryType::Symlink)
}

impl Repository {
    pub fn list_tree(
        &self,
        tree: &ObjectId,
        prefix: Option<&RelativePath>,
        max_entries: usize,
    ) -> Result<TreeListing, GitError> {
        let mut listing = TreeListing::default();
        let mut start = (*tree, None);
        if let Some(prefix) = prefix {
            match self.entry_in_tree(tree, prefix)? {
                None => return Ok(listing),
                Some(entry) if entry.is_tree() => start = (entry.id, Some(prefix.clone())),
                Some(entry) => {
                    listing.files.push(TreeFile {
                        path: prefix.clone(),
                        mode: entry.mode,
                        id: entry.id,
                    });
                    return Ok(listing);
                }
            }
        }
        let mut frames = vec![Frame { base: start.1, entries: self.tree(&start.0)?, next: 0 }];
        while let Some(frame) = frames.last_mut() {
            let Some(entry) = frame.entries.get(frame.next).cloned() else {
                frames.pop();
                continue;
            };
            frame.next += 1;
            let Some(path) = join_name(frame.base.as_ref(), &entry.name) else {
                listing.skipped_names += 1;
                continue;
            };
            if entry.is_tree() {
                let entries = self.tree(&entry.id)?;
                frames.push(Frame { base: Some(path), entries, next: 0 });
                continue;
            }
            if listing.files.len() >= max_entries {
                listing.truncated = true;
                return Ok(listing);
            }
            listing.files.push(TreeFile { path, mode: entry.mode, id: entry.id });
        }
        Ok(listing)
    }

    fn tree_or_empty(&self, id: Option<ObjectId>) -> Result<Vec<TreeEntry>, GitError> {
        match id {
            Some(id) => self.tree(&id),
            None => Ok(Vec::new()),
        }
    }

    pub fn diff_trees(
        &self,
        old: Option<&ObjectId>,
        new: Option<&ObjectId>,
        options: &DiffOptions,
    ) -> Result<DiffOutcome, GitError> {
        let mut outcome = DiffOutcome::default();
        let mut stack: Vec<(Option<RelativePath>, Option<ObjectId>, Option<ObjectId>)> =
            vec![(None, old.copied(), new.copied())];
        'walk: while let Some((base, old_id, new_id)) = stack.pop() {
            if old_id == new_id {
                continue;
            }
            let old_entries = self.tree_or_empty(old_id)?;
            let new_entries = self.tree_or_empty(new_id)?;
            let mut names: BTreeMap<&[u8], (Option<&TreeEntry>, Option<&TreeEntry>)> =
                BTreeMap::new();
            for entry in &old_entries {
                names.entry(entry.name.as_slice()).or_default().0 = Some(entry);
            }
            for entry in &new_entries {
                names.entry(entry.name.as_slice()).or_default().1 = Some(entry);
            }
            for (name, (before, after)) in names {
                if let (Some(before), Some(after)) = (before, after)
                    && before.id == after.id
                    && before.mode == after.mode
                {
                    continue;
                }
                let Some(path) = join_name(base.as_ref(), name) else {
                    outcome.skipped_names += 1;
                    continue;
                };
                if let Some(spec) = &options.pathspec
                    && !path.starts_with(spec)
                    && !spec.starts_with(&path)
                {
                    continue;
                }
                if let Some(before) = before.filter(|entry| entry.is_tree()) {
                    let counterpart = after.filter(|entry| entry.is_tree()).map(|entry| entry.id);
                    stack.push((Some(path.clone()), Some(before.id), counterpart));
                }
                if let Some(after) = after.filter(|entry| entry.is_tree())
                    && !before.is_some_and(TreeEntry::is_tree)
                {
                    stack.push((Some(path.clone()), None, Some(after.id)));
                }
                let before = before.filter(|entry| !entry.is_tree());
                let after = after.filter(|entry| !entry.is_tree());
                let change = match (before, after) {
                    (Some(before), Some(after)) => Some(Change::Modified {
                        path,
                        old_id: before.id,
                        new_id: after.id,
                        old_mode: before.mode,
                        new_mode: after.mode,
                    }),
                    (Some(before), None) => {
                        Some(Change::Deleted { path, id: before.id, mode: before.mode })
                    }
                    (None, Some(after)) => {
                        Some(Change::Added { path, id: after.id, mode: after.mode })
                    }
                    (None, None) => None,
                };
                if let Some(change) = change {
                    if outcome.changes.len() >= options.max_changes {
                        outcome.truncated = true;
                        break 'walk;
                    }
                    outcome.changes.push(change);
                }
            }
        }
        if options.detect_renames {
            outcome.changes = detect_exact_renames(outcome.changes);
        }
        outcome.changes.sort_by(|left, right| left.path().cmp(right.path()));
        Ok(outcome)
    }

    pub fn diff_commit(
        &self,
        commit: &ObjectId,
        options: &DiffOptions,
    ) -> Result<DiffOutcome, GitError> {
        let current = self.commit(commit)?;
        let parent_tree = match current.parents.first() {
            Some(parent) => match self.commit(parent) {
                Ok(parent) => Some(parent.tree),
                Err(GitError::MissingObject { .. }) => None,
                Err(error) => return Err(error),
            },
            None => None,
        };
        self.diff_trees(parent_tree.as_ref(), Some(&current.tree), options)
    }
}

fn detect_exact_renames(changes: Vec<Change>) -> Vec<Change> {
    let empty = ObjectId::hash_object(ObjectKind::Blob, b"");
    let mut deleted: BTreeMap<ObjectId, Vec<usize>> = BTreeMap::new();
    for (index, change) in changes.iter().enumerate() {
        if let Change::Deleted { id, mode, .. } = change
            && *id != empty
            && is_content_entry(*mode)
        {
            deleted.entry(*id).or_default().push(index);
        }
    }
    let mut consumed: HashSet<usize> = HashSet::new();
    let mut renamed: HashMap<usize, Change> = HashMap::new();
    for (index, change) in changes.iter().enumerate() {
        let Change::Added { path, id, mode } = change else {
            continue;
        };
        if !is_content_entry(*mode) {
            continue;
        }
        let Some(candidates) = deleted.get_mut(id) else {
            continue;
        };
        if candidates.is_empty() {
            continue;
        }
        let position = candidates
            .iter()
            .position(|candidate| changes[*candidate].path().file_name() == path.file_name())
            .unwrap_or(0);
        let source = candidates.remove(position);
        if let Change::Deleted { path: from, mode: old_mode, .. } = &changes[source] {
            consumed.insert(source);
            renamed.insert(
                index,
                Change::Renamed {
                    from: from.clone(),
                    to: path.clone(),
                    id: *id,
                    old_mode: *old_mode,
                    new_mode: *mode,
                },
            );
        }
    }
    changes
        .into_iter()
        .enumerate()
        .filter(|(index, _)| !consumed.contains(index))
        .map(|(index, change)| renamed.remove(&index).unwrap_or(change))
        .collect()
}
