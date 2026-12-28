use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use serde::Serialize;

use super::error::GitError;
use super::id::ObjectId;
use super::limits::GitLimits;
use crate::path::RelativePath;
use crate::root::{EntryKind, RootError, WalkLimits, WorkspaceRoot};

const MAX_SYMBOLIC_DEPTH: usize = 6;
const MAX_REFERENCE_FILE_BYTES: u64 = 4096;
const MAX_NAME_BYTES: usize = 1024;
const PER_WORKTREE: [&str; 3] = ["refs/bisect/", "refs/worktree/", "refs/rewritten/"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RefValue {
    Direct(ObjectId),
    Symbolic(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Reference {
    pub name: String,
    pub target: ObjectId,
    pub peeled: Option<ObjectId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Head {
    Branch { reference: String, target: Option<ObjectId> },
    Detached { target: ObjectId },
}

#[derive(Clone, Debug, Default)]
struct PackedRefs {
    entries: BTreeMap<String, (ObjectId, Option<ObjectId>)>,
}

#[derive(Debug)]
pub(crate) struct RefStore {
    git_dir: WorkspaceRoot,
    common_dir: WorkspaceRoot,
    limits: GitLimits,
    packed: Mutex<Option<Arc<PackedRefs>>>,
}

pub(crate) fn validate_reference_name(name: &str) -> Result<Vec<&str>, GitError> {
    let bad = || GitError::BadReferenceName { name: name.to_owned() };
    if name.is_empty() || name.len() > MAX_NAME_BYTES || name == "@" || name.contains("@{") {
        return Err(bad());
    }
    let components: Vec<&str> = name.split('/').collect();
    for component in &components {
        let forbidden = component.is_empty()
            || component.starts_with('.')
            || std::path::Path::new(component)
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("lock"))
            || component.ends_with('.')
            || component.contains("..")
            || component
                .chars()
                .any(|character| character.is_control() || " ~^:?*[\\".contains(character));
        if forbidden {
            return Err(bad());
        }
    }
    if components.len() == 1
        && !components[0].bytes().all(|byte| byte.is_ascii_uppercase() || byte == b'_')
    {
        return Err(bad());
    }
    Ok(components)
}

fn is_per_worktree(name: &str) -> bool {
    !name.contains('/') || PER_WORKTREE.iter().any(|prefix| name.starts_with(prefix))
}

impl RefStore {
    pub(crate) fn new(
        git_dir: WorkspaceRoot,
        common_dir: WorkspaceRoot,
        limits: &GitLimits,
    ) -> Self {
        Self { git_dir, common_dir, limits: limits.clone(), packed: Mutex::new(None) }
    }

    fn root_for(&self, name: &str) -> &WorkspaceRoot {
        if is_per_worktree(name) { &self.git_dir } else { &self.common_dir }
    }

    fn packed(&self) -> Result<Arc<PackedRefs>, GitError> {
        let mut slot = self.packed.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = slot.as_ref() {
            return Ok(Arc::clone(existing));
        }
        let parsed =
            match self.common_dir.read_file_of(&["packed-refs"], self.limits.max_packed_refs_bytes)
            {
                Ok(bytes) => parse_packed_refs(&bytes, self.limits.max_refs)?,
                Err(RootError::NotFound { .. }) => PackedRefs::default(),
                Err(RootError::TooLarge { .. }) => {
                    return Err(GitError::LimitExceeded {
                        what: "packed-refs size",
                        limit: self.limits.max_packed_refs_bytes,
                    });
                }
                Err(error) => return Err(error.into()),
            };
        let parsed = Arc::new(parsed);
        *slot = Some(Arc::clone(&parsed));
        Ok(parsed)
    }

    pub(crate) fn read_loose(&self, name: &str) -> Result<Option<RefValue>, GitError> {
        let components = validate_name_or_head(name)?;
        let bytes = match self.root_for(name).read_file_of(&components, MAX_REFERENCE_FILE_BYTES) {
            Ok(bytes) => bytes,
            Err(
                RootError::NotFound { .. }
                | RootError::NotDirectory { .. }
                | RootError::NotRegular { .. },
            ) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        parse_reference_file(name, &bytes).map(Some)
    }

    pub(crate) fn read_value(&self, name: &str) -> Result<Option<RefValue>, GitError> {
        if let Some(value) = self.read_loose(name)? {
            return Ok(Some(value));
        }
        if name == "HEAD" {
            return Ok(None);
        }
        Ok(self.packed()?.entries.get(name).map(|(id, _)| RefValue::Direct(*id)))
    }

    pub(crate) fn resolve(&self, name: &str) -> Result<Option<ObjectId>, GitError> {
        let mut current = name.to_owned();
        for _ in 0..MAX_SYMBOLIC_DEPTH {
            match self.read_value(&current)? {
                None => return Ok(None),
                Some(RefValue::Direct(id)) => return Ok(Some(id)),
                Some(RefValue::Symbolic(target)) => current = target,
            }
        }
        Err(GitError::LimitExceeded {
            what: "symbolic reference depth",
            limit: MAX_SYMBOLIC_DEPTH as u64,
        })
    }

    pub(crate) fn head(&self) -> Result<Head, GitError> {
        match self.read_loose("HEAD")? {
            Some(RefValue::Direct(id)) => Ok(Head::Detached { target: id }),
            Some(RefValue::Symbolic(reference)) => {
                let target = self.resolve(&reference)?;
                Ok(Head::Branch { reference, target })
            }
            None => Err(GitError::NotARepository { path: "HEAD is missing".to_owned() }),
        }
    }

    pub(crate) fn list(&self, prefix: &str) -> Result<Vec<Reference>, GitError> {
        let mut found: BTreeMap<String, Reference> = BTreeMap::new();
        for (name, (id, peeled)) in &self.packed()?.entries {
            if name.starts_with(prefix) {
                found.insert(
                    name.clone(),
                    Reference { name: name.clone(), target: *id, peeled: *peeled },
                );
            }
        }
        let refs_root = RelativePath::parse("refs")?;
        let directory = prefix.rfind('/').map_or("refs", |position| &prefix[..position]);
        let walk_start = RelativePath::parse(directory)
            .ok()
            .filter(|path| path.starts_with(&refs_root))
            .unwrap_or(refs_root);
        let walk = match self.common_dir.walk(
            Some(&walk_start),
            WalkLimits { max_entries: self.limits.max_refs, max_depth: 32 },
        ) {
            Ok(walk) => walk,
            Err(RootError::NotFound { .. } | RootError::NotDirectory { .. }) => {
                return Ok(found.into_values().collect());
            }
            Err(error) => return Err(error.into()),
        };
        for entry in walk.entries {
            if entry.metadata.kind != EntryKind::File {
                continue;
            }
            let name = entry.path.to_string();
            if !name.starts_with(prefix) || validate_reference_name(&name).is_err() {
                continue;
            }
            if let Some(value) = self.read_loose(&name)? {
                let target = match value {
                    RefValue::Direct(id) => Some(id),
                    RefValue::Symbolic(target) => self.resolve(&target)?,
                };
                if let Some(target) = target {
                    let peeled = found.get(&name).and_then(|existing| {
                        if existing.target == target { existing.peeled } else { None }
                    });
                    found.insert(name.clone(), Reference { name, target, peeled });
                }
            }
            if found.len() > self.limits.max_refs {
                return Err(GitError::LimitExceeded {
                    what: "references",
                    limit: self.limits.max_refs as u64,
                });
            }
        }
        Ok(found.into_values().collect())
    }
}

fn validate_name_or_head(name: &str) -> Result<Vec<&str>, GitError> {
    if name == "HEAD" {
        return Ok(vec!["HEAD"]);
    }
    validate_reference_name(name)
}

fn parse_reference_file(name: &str, bytes: &[u8]) -> Result<RefValue, GitError> {
    let corrupt = |reason| GitError::CorruptFile { file: name.to_owned(), reason };
    let text = std::str::from_utf8(bytes).map_err(|_| corrupt("not text"))?.trim();
    if let Some(target) = text.strip_prefix("ref:") {
        let target = target.trim();
        validate_reference_name(target)
            .map_err(|_| corrupt("symbolic reference to an invalid name"))?;
        return Ok(RefValue::Symbolic(target.to_owned()));
    }
    ObjectId::from_hex(text).map(RefValue::Direct).ok_or_else(|| corrupt("not an object name"))
}

fn parse_packed_refs(bytes: &[u8], max_refs: usize) -> Result<PackedRefs, GitError> {
    let corrupt = |reason| GitError::CorruptFile { file: "packed-refs".to_owned(), reason };
    let text = std::str::from_utf8(bytes).map_err(|_| corrupt("not text"))?;
    let mut packed = PackedRefs::default();
    let mut last: Option<String> = None;
    for line in text.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(peeled) = line.strip_prefix('^') {
            let id = ObjectId::from_hex(peeled.trim())
                .ok_or_else(|| corrupt("bad peeled object name"))?;
            let name = last.as_ref().ok_or_else(|| corrupt("peeled line without a reference"))?;
            if let Some(entry) = packed.entries.get_mut(name) {
                entry.1 = Some(id);
            }
            continue;
        }
        let (hex, name) = line.split_once(' ').ok_or_else(|| corrupt("malformed line"))?;
        let id = ObjectId::from_hex(hex).ok_or_else(|| corrupt("bad object name"))?;
        if validate_reference_name(name).is_err() {
            return Err(corrupt("invalid reference name"));
        }
        if packed.entries.len() >= max_refs {
            return Err(GitError::LimitExceeded {
                what: "packed references",
                limit: max_refs as u64,
            });
        }
        packed.entries.insert(name.to_owned(), (id, None));
        last = Some(name.to_owned());
    }
    Ok(packed)
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;
    use std::fs;

    use tempfile::TempDir;

    use super::{Head, RefStore, parse_packed_refs, validate_reference_name};
    use crate::git::error::GitError;
    use crate::git::id::ObjectId;
    use crate::git::limits::GitLimits;
    use crate::root::WorkspaceRoot;

    fn id(byte: u8) -> ObjectId {
        ObjectId::from_bytes([byte; 20])
    }

    fn store(directory: &TempDir) -> RefStore {
        let root = WorkspaceRoot::open(directory.path()).unwrap();
        RefStore::new(root.try_clone().unwrap(), root, &GitLimits::default())
    }

    fn write(directory: &TempDir, path: &str, text: &str) {
        let full = directory.path().join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, text).unwrap();
    }

    #[test]
    fn reference_names_follow_the_git_rules() {
        for good in
            ["refs/heads/main", "refs/tags/v1.0", "refs/heads/feature/x-1", "HEAD", "FETCH_HEAD"]
        {
            assert!(validate_reference_name(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "@",
            "main",
            "refs//x",
            "/refs/x",
            "refs/x/",
            "refs/.hidden",
            "refs/x.lock",
            "refs/a..b",
            "refs/a b",
            "refs/a~b",
            "refs/a^b",
            "refs/a:b",
            "refs/a?b",
            "refs/a*b",
            "refs/a[b",
            "refs/a\\b",
            "refs/a\nb",
            "refs/x@{1}",
            "refs/x.",
            "refs/../x",
            "refs/./x",
        ] {
            assert!(validate_reference_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn head_is_a_branch_with_or_without_a_commit_or_detached() {
        let directory = TempDir::new().unwrap();
        write(&directory, "HEAD", "ref: refs/heads/main\n");
        let refs = store(&directory);
        assert_eq!(
            refs.head().unwrap(),
            Head::Branch { reference: "refs/heads/main".to_owned(), target: None }
        );
        write(&directory, "refs/heads/main", &format!("{}\n", id(1)));
        assert_eq!(
            refs.head().unwrap(),
            Head::Branch { reference: "refs/heads/main".to_owned(), target: Some(id(1)) }
        );
        write(&directory, "HEAD", &format!("{}\n", id(2)));
        assert_eq!(refs.head().unwrap(), Head::Detached { target: id(2) });
    }

    #[test]
    fn loose_references_win_over_packed_ones_and_both_are_listed() {
        let directory = TempDir::new().unwrap();
        write(
            &directory,
            "packed-refs",
            &format!(
                "# pack-refs with: peeled fully-peeled sorted\n{} refs/heads/old\n{} refs/tags/v1\n^{}\n{} refs/heads/main\n",
                id(1),
                id(2),
                id(3),
                id(4)
            ),
        );
        write(&directory, "refs/heads/main", &format!("{}\n", id(9)));
        write(&directory, "refs/heads/new", &format!("{}\n", id(5)));
        let refs = store(&directory);
        assert_eq!(refs.resolve("refs/heads/main").unwrap(), Some(id(9)));
        assert_eq!(refs.resolve("refs/heads/old").unwrap(), Some(id(1)));
        assert_eq!(refs.resolve("refs/heads/missing").unwrap(), None);
        let names: Vec<_> =
            refs.list("refs/heads/").unwrap().into_iter().map(|reference| reference.name).collect();
        assert_eq!(names, ["refs/heads/main", "refs/heads/new", "refs/heads/old"]);
        let tags = refs.list("refs/tags/").unwrap();
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].peeled, Some(id(3)));
        assert_eq!(refs.list("refs/").unwrap().len(), 4);
    }

    #[test]
    fn symbolic_references_are_followed_but_loops_are_stopped() {
        let directory = TempDir::new().unwrap();
        write(&directory, "refs/heads/a", "ref: refs/heads/b\n");
        write(&directory, "refs/heads/b", &format!("{}\n", id(7)));
        write(&directory, "refs/heads/x", "ref: refs/heads/y\n");
        write(&directory, "refs/heads/y", "ref: refs/heads/x\n");
        let refs = store(&directory);
        assert_eq!(refs.resolve("refs/heads/a").unwrap(), Some(id(7)));
        assert!(matches!(
            refs.resolve("refs/heads/x"),
            Err(GitError::LimitExceeded { what: "symbolic reference depth", .. })
        ));
    }

    #[test]
    fn damaged_reference_files_are_reported_not_trusted() {
        let directory = TempDir::new().unwrap();
        write(&directory, "refs/heads/bad", "not an object name\n");
        write(&directory, "refs/heads/up", "ref: ../../etc/passwd\n");
        write(&directory, "packed-refs", "zzzz refs/heads/x\n");
        let refs = store(&directory);
        assert!(matches!(refs.resolve("refs/heads/bad"), Err(GitError::CorruptFile { .. })));
        assert!(matches!(refs.resolve("refs/heads/up"), Err(GitError::CorruptFile { .. })));
        assert!(matches!(refs.resolve("refs/heads/x"), Err(GitError::CorruptFile { .. })));
    }

    #[test]
    fn a_reference_that_is_a_symbolic_link_is_not_followed() {
        let directory = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        fs::write(outside.path().join("secret"), format!("{}\n", id(1))).unwrap();
        fs::create_dir_all(directory.path().join("refs/heads")).unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret"),
            directory.path().join("refs/heads/leak"),
        )
        .unwrap();
        std::os::unix::fs::symlink(outside.path(), directory.path().join("refs/tags")).unwrap();
        let refs = store(&directory);
        assert!(refs.resolve("refs/heads/leak").is_err());
        assert!(refs.resolve("refs/tags/secret").is_err());
        assert!(
            refs.list("refs/").unwrap().iter().all(|reference| reference.name != "refs/heads/leak")
        );
    }

    #[test]
    fn packed_references_are_bounded() {
        let mut text = String::new();
        for number in 0..10 {
            let _ = writeln!(text, "{} refs/heads/b{number}", id(1));
        }
        assert!(matches!(
            parse_packed_refs(text.as_bytes(), 5),
            Err(GitError::LimitExceeded { what: "packed references", .. })
        ));
        assert_eq!(parse_packed_refs(text.as_bytes(), 10).unwrap().entries.len(), 10);
        assert!(parse_packed_refs(b"^0000000000000000000000000000000000000000\n", 10).is_err());
    }
}
