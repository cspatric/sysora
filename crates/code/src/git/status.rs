use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

use serde::Serialize;

use super::error::GitError;
use super::id::{ObjectId, ObjectKind};
use super::index::{IndexEntry, parse_index};
use super::object::EntryType;
use super::refs::Head;
use super::repo::Repository;
use crate::path::RelativePath;
use crate::root::{EntryKind, RootError};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusKind {
    Added,
    Modified,
    Deleted,
    TypeChanged,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StatusEntry {
    pub path: RelativePath,
    pub kind: StatusKind,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Status {
    pub branch: Option<String>,
    pub head: Option<ObjectId>,
    pub staged: Vec<StatusEntry>,
    pub unstaged: Vec<StatusEntry>,
    pub conflicted: Vec<RelativePath>,
    pub unverified: Vec<RelativePath>,
    pub skipped_names: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatusOptions {
    pub max_hash_bytes: u64,
}

impl Default for StatusOptions {
    fn default() -> Self {
        Self { max_hash_bytes: 16 * 1024 * 1024 }
    }
}

enum Worktree {
    Clean,
    Changed(StatusKind),
    Unverified,
}

impl Repository {
    pub fn status(&self, options: &StatusOptions) -> Result<Status, GitError> {
        let work_tree = self.work_tree.as_ref().ok_or(GitError::BareRepository)?;
        let limits = self.limits();
        let index_bytes = match self.git_dir.read_file_of(&["index"], limits.max_index_bytes) {
            Ok(bytes) => bytes,
            Err(RootError::NotFound { .. }) => Vec::new(),
            Err(RootError::TooLarge { .. }) => {
                return Err(GitError::LimitExceeded {
                    what: "index size",
                    limit: limits.max_index_bytes,
                });
            }
            Err(error) => return Err(error.into()),
        };
        let entries = if index_bytes.is_empty() {
            Vec::new()
        } else {
            parse_index(&index_bytes, limits.max_index_entries)?
        };
        let index_time = self
            .git_dir
            .metadata_of(&["index"])?
            .map(|metadata| (metadata.modified_seconds, metadata.modified_nanos));
        let mut status = Status::default();
        let head = self.head()?;
        let head_commit = match head {
            Head::Branch { reference, target } => {
                status.branch = Some(reference);
                target
            }
            Head::Detached { target } => Some(target),
        };
        status.head = head_commit;
        let mut head_files: BTreeMap<RelativePath, (u32, ObjectId)> = BTreeMap::new();
        if let Some(commit) = head_commit {
            let tree = self.commit(&commit)?.tree;
            let listing = self.list_tree(&tree, None, limits.max_index_entries)?;
            status.skipped_names += listing.skipped_names;
            for file in listing.files {
                head_files.insert(file.path, (file.mode, file.id));
            }
        }
        let mut staged_paths: BTreeMap<RelativePath, &IndexEntry> = BTreeMap::new();
        let mut conflicted: BTreeSet<RelativePath> = BTreeSet::new();
        for entry in &entries {
            let Ok(path) = RelativePath::parse_bytes(&entry.path) else {
                status.skipped_names += 1;
                continue;
            };
            if entry.stage != 0 {
                conflicted.insert(path);
                continue;
            }
            staged_paths.insert(path, entry);
        }
        for (path, entry) in &staged_paths {
            if entry.intent_to_add {
                status.unstaged.push(StatusEntry { path: path.clone(), kind: StatusKind::Added });
                continue;
            }
            match head_files.get(path) {
                None => {
                    status.staged.push(StatusEntry { path: path.clone(), kind: StatusKind::Added });
                }
                Some((mode, id)) if *mode != entry.mode || *id != entry.id => {
                    let same_type = std::mem::discriminant(&EntryType::from_mode(*mode))
                        == std::mem::discriminant(&EntryType::from_mode(entry.mode));
                    let kind =
                        if same_type { StatusKind::Modified } else { StatusKind::TypeChanged };
                    status.staged.push(StatusEntry { path: path.clone(), kind });
                }
                Some(_) => {}
            }
            if entry.skip_worktree {
                continue;
            }
            match worktree_state(work_tree, entry, path, index_time, *options)? {
                Worktree::Clean => {}
                Worktree::Changed(kind) => {
                    status.unstaged.push(StatusEntry { path: path.clone(), kind });
                }
                Worktree::Unverified => status.unverified.push(path.clone()),
            }
        }
        for path in head_files.keys() {
            if !staged_paths.contains_key(path) && !conflicted.contains(path) {
                status.staged.push(StatusEntry { path: path.clone(), kind: StatusKind::Deleted });
            }
        }
        status.staged.sort_by(|left, right| left.path.cmp(&right.path));
        status.unstaged.sort_by(|left, right| left.path.cmp(&right.path));
        status.conflicted = conflicted.into_iter().collect();
        Ok(status)
    }
}

fn worktree_state(
    work_tree: &crate::root::WorkspaceRoot,
    entry: &IndexEntry,
    path: &RelativePath,
    index_time: Option<(i64, u32)>,
    options: StatusOptions,
) -> Result<Worktree, GitError> {
    let expected = EntryType::from_mode(entry.mode);
    if expected == EntryType::Gitlink {
        return Ok(Worktree::Clean);
    }
    let components: Vec<&str> = path.components().collect();
    let metadata = match work_tree.metadata_of(&components) {
        Ok(Some(metadata)) => metadata,
        Ok(None)
        | Err(
            RootError::NotFound { .. } | RootError::NotDirectory { .. } | RootError::Symlink { .. },
        ) => return Ok(Worktree::Changed(StatusKind::Deleted)),
        Err(error) => return Err(error.into()),
    };
    let matches_kind = matches!(
        (expected, metadata.kind),
        (EntryType::File { .. }, EntryKind::File) | (EntryType::Symlink, EntryKind::Symlink)
    );
    if !matches_kind {
        return Ok(Worktree::Changed(StatusKind::TypeChanged));
    }
    if let EntryType::File { executable } = expected
        && executable != metadata.is_executable()
    {
        return Ok(Worktree::Changed(StatusKind::Modified));
    }
    let racy = index_time.is_some_and(|(seconds, nanos)| {
        (i64::from(entry.mtime_seconds), entry.mtime_nanos) >= (seconds, nanos)
    });
    let stat_matches = u64::from(entry.size) == metadata.size % (1 << 32)
        && i64::from(entry.mtime_seconds) == metadata.modified_seconds
        && entry.mtime_nanos == metadata.modified_nanos;
    if stat_matches && !racy {
        return Ok(Worktree::Clean);
    }
    let content = if expected == EntryType::Symlink {
        work_tree.read_link(path)?.into_bytes()
    } else {
        if metadata.size > options.max_hash_bytes {
            return Ok(Worktree::Unverified);
        }
        let mut file = work_tree.open_file(path)?;
        let mut content = Vec::with_capacity(usize::try_from(metadata.size).unwrap_or(0));
        let limit = options.max_hash_bytes.saturating_add(1);
        if (&mut file).take(limit).read_to_end(&mut content).is_err() {
            return Ok(Worktree::Unverified);
        }
        content
    };
    if ObjectId::hash_object(ObjectKind::Blob, &content) == entry.id {
        Ok(Worktree::Clean)
    } else {
        Ok(Worktree::Changed(StatusKind::Modified))
    }
}
