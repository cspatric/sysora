use serde::Serialize;
use sha2::{Digest as _, Sha256};
use sysora_code::{EntryKind, WalkLimits, WorkspaceRoot};

use crate::copy::CopyLimits;
use crate::error::CoderError;
use crate::util::hex;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TreeDigest {
    pub files: usize,
    pub bytes: u64,
    pub digest: String,
}

pub fn digest_tree(
    root: &WorkspaceRoot,
    skip: &dyn Fn(&str) -> bool,
    limits: &CopyLimits,
) -> Result<TreeDigest, CoderError> {
    let walk = root.walk_skipping(
        None,
        WalkLimits { max_entries: limits.max_files.saturating_mul(2).max(16), max_depth: 64 },
        skip,
    )?;
    if walk.truncated {
        return Err(CoderError::LimitExceeded {
            what: "entries in the tree",
            limit: limits.max_files as u64,
        });
    }
    let mut entries = walk.entries;
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    let mut hasher = Sha256::new();
    let mut files = 0_usize;
    let mut bytes = 0_u64;
    for entry in entries {
        hasher.update(entry.path.as_str().as_bytes());
        hasher.update([0]);
        match entry.metadata.kind {
            EntryKind::Directory => hasher.update(b"d"),
            EntryKind::File => {
                let content = root.read_file(&entry.path, limits.max_file_bytes)?;
                hasher.update(if entry.metadata.is_executable() { b"x" } else { b"f" });
                hasher.update(u64::try_from(content.len()).unwrap_or(u64::MAX).to_le_bytes());
                hasher.update(&content);
                files += 1;
                bytes = bytes.saturating_add(content.len() as u64);
            }
            EntryKind::Symlink => {
                hasher.update(b"l");
                hasher.update(root.read_link(&entry.path)?.as_bytes());
            }
            EntryKind::Other => hasher.update(b"o"),
        }
        hasher.update([0]);
    }
    Ok(TreeDigest { files, bytes, digest: hex(&hasher.finalize()) })
}

#[cfg(test)]
mod tests {
    use sysora_code::{RelativePath, WorkspaceRoot, WriteMode};

    use super::digest_tree;
    use crate::copy::CopyLimits;

    fn rel(text: &str) -> RelativePath {
        RelativePath::parse(text).unwrap()
    }

    #[test]
    fn the_digest_changes_with_content_mode_and_names_and_not_with_order() {
        let directory = tempfile::tempdir().unwrap();
        let root = WorkspaceRoot::open(directory.path()).unwrap();
        root.write_file(&rel("a.txt"), b"one", false, WriteMode::CreateNew).unwrap();
        root.write_file(&rel("dir/b.txt"), b"two", false, WriteMode::CreateNew).unwrap();
        let limits = CopyLimits::default();
        let first = digest_tree(&root, &|_| false, &limits).unwrap();
        assert_eq!(first.files, 2);
        assert_eq!(first.bytes, 6);
        assert_eq!(first, digest_tree(&root, &|_| false, &limits).unwrap());
        root.write_file(&rel("a.txt"), b"One", false, WriteMode::Replace).unwrap();
        let content = digest_tree(&root, &|_| false, &limits).unwrap();
        assert_ne!(first.digest, content.digest);
        root.write_file(&rel("a.txt"), b"One", true, WriteMode::Replace).unwrap();
        let mode = digest_tree(&root, &|_| false, &limits).unwrap();
        assert_ne!(content.digest, mode.digest);
        root.remove_file(&rel("a.txt")).unwrap();
        root.write_file(&rel("c.txt"), b"One", false, WriteMode::CreateNew).unwrap();
        assert_ne!(mode.digest, digest_tree(&root, &|_| false, &limits).unwrap().digest);
    }

    #[test]
    fn skipped_names_do_not_count() {
        let directory = tempfile::tempdir().unwrap();
        let root = WorkspaceRoot::open(directory.path()).unwrap();
        root.write_file(&rel("a"), b"1", false, WriteMode::CreateNew).unwrap();
        let before = digest_tree(&root, &|name| name == "cache", &CopyLimits::default()).unwrap();
        root.write_file(&rel("cache/x"), b"2", false, WriteMode::CreateNew).unwrap();
        let after = digest_tree(&root, &|name| name == "cache", &CopyLimits::default()).unwrap();
        assert_eq!(before, after);
    }
}
