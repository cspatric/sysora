use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};

use super::error::GitError;
use super::id::{ObjectId, ObjectKind, hex_value};
use super::limits::GitLimits;
use super::loose::{RawObject, read_loose};
use super::pack::{BaseResolver, Pack};
use crate::root::{RootError, WorkspaceRoot};

const ALTERNATES: [&str; 3] = ["objects", "info", "alternates"];
const MAX_REFERENCE_NESTING: usize = 64;

#[derive(Debug, Default)]
struct ObjectCache {
    capacity: usize,
    used: usize,
    order: VecDeque<ObjectId>,
    entries: HashMap<ObjectId, Arc<RawObject>>,
}

impl ObjectCache {
    fn new(capacity: usize) -> Self {
        Self { capacity, ..Self::default() }
    }

    fn get(&self, id: &ObjectId) -> Option<Arc<RawObject>> {
        self.entries.get(id).cloned()
    }

    fn insert(&mut self, id: ObjectId, object: Arc<RawObject>) {
        let size = object.data.len() + 64;
        if size > self.capacity / 4 || self.entries.contains_key(&id) {
            return;
        }
        while self.used + size > self.capacity {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(removed) = self.entries.remove(&oldest) {
                self.used -= removed.data.len() + 64;
            }
        }
        self.used += size;
        self.order.push_back(id);
        self.entries.insert(id, object);
    }
}

#[derive(Debug)]
pub(crate) struct Odb {
    root: WorkspaceRoot,
    packs: Vec<Pack>,
    limits: GitLimits,
    cache: Mutex<ObjectCache>,
    alternates: bool,
}

impl Odb {
    pub(crate) fn open(root: WorkspaceRoot, limits: &GitLimits) -> Result<Self, GitError> {
        let alternates = root.metadata_of(&ALTERNATES)?.is_some();
        let mut packs = Vec::new();
        let names = match root.list_names(&["objects", "pack"], usize::MAX) {
            Ok(names) => names,
            Err(RootError::NotFound { .. }) => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        for name in &names {
            let Some(stem) = name.strip_suffix(".idx") else {
                continue;
            };
            let pack_name = format!("{stem}.pack");
            if !names.contains(&pack_name) {
                continue;
            }
            if packs.len() >= limits.max_packs {
                return Err(GitError::LimitExceeded {
                    what: "pack files",
                    limit: limits.max_packs as u64,
                });
            }
            let index = root.open_file_of(&["objects", "pack", name])?;
            let data = root.open_file_of(&["objects", "pack", &pack_name])?;
            packs.push(Pack::open(stem, index, data)?);
        }
        Ok(Self {
            root,
            packs,
            limits: limits.clone(),
            cache: Mutex::new(ObjectCache::new(limits.cache_bytes)),
            alternates,
        })
    }

    pub(crate) fn uses_alternates(&self) -> bool {
        self.alternates
    }

    pub(crate) fn pack_count(&self) -> usize {
        self.packs.len()
    }

    pub(crate) fn limits(&self) -> &GitLimits {
        &self.limits
    }

    fn cached(&self, id: &ObjectId) -> Option<Arc<RawObject>> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner).get(id)
    }

    fn remember(&self, id: ObjectId, object: &Arc<RawObject>) {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner).insert(id, Arc::clone(object));
    }

    pub(crate) fn try_read(&self, id: &ObjectId) -> Result<Option<Arc<RawObject>>, GitError> {
        self.try_read_at_depth(id, 0)
    }

    fn try_read_at_depth(
        &self,
        id: &ObjectId,
        depth: usize,
    ) -> Result<Option<Arc<RawObject>>, GitError> {
        if depth > MAX_REFERENCE_NESTING {
            return Err(GitError::LimitExceeded {
                what: "nested reference deltas",
                limit: MAX_REFERENCE_NESTING as u64,
            });
        }
        if let Some(object) = self.cached(id) {
            return Ok(Some(object));
        }
        if let Some(object) = read_loose(&self.root, id, &self.limits)? {
            let object = Arc::new(object);
            self.remember(*id, &object);
            return Ok(Some(object));
        }
        for pack in &self.packs {
            if let Some(offset) = pack.find(id)? {
                let object = pack.read_at(self, id, offset, depth, &self.limits)?;
                if ObjectId::hash_object(object.kind, &object.data) != *id {
                    return Err(GitError::CorruptObject {
                        id: *id,
                        reason: "content does not match the object name",
                    });
                }
                let object = Arc::new(object);
                self.remember(*id, &object);
                return Ok(Some(object));
            }
        }
        Ok(None)
    }

    pub(crate) fn read(&self, id: &ObjectId) -> Result<Arc<RawObject>, GitError> {
        self.try_read(id)?.ok_or(GitError::MissingObject { id: *id })
    }

    pub(crate) fn read_kind(
        &self,
        id: &ObjectId,
        expected: ObjectKind,
    ) -> Result<Arc<RawObject>, GitError> {
        let object = self.read(id)?;
        if object.kind != expected {
            return Err(GitError::WrongKind { id: *id, expected, found: object.kind });
        }
        Ok(object)
    }

    pub(crate) fn contains(&self, id: &ObjectId) -> Result<bool, GitError> {
        let hex = id.to_hex();
        if self.root.metadata_of(&["objects", &hex[..2], &hex[2..]])?.is_some() {
            return Ok(true);
        }
        for pack in &self.packs {
            if pack.find(id)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(crate) fn expand(&self, prefix: &str) -> Result<ObjectId, GitError> {
        let bad = |reason| GitError::BadRevision { spec: prefix.to_owned(), reason };
        if prefix.len() < 4 || prefix.len() > 40 {
            return Err(bad("an abbreviated object name needs 4 to 40 hexadecimal digits"));
        }
        let nibbles: Vec<u8> = prefix
            .bytes()
            .map(hex_value)
            .collect::<Option<_>>()
            .ok_or_else(|| bad("not a hexadecimal object name"))?;
        let mut found: Vec<ObjectId> = Vec::new();
        let first = prefix[..2].to_ascii_lowercase();
        let names = match self.root.list_names(&["objects", &first], usize::MAX) {
            Ok(names) => names,
            Err(RootError::NotFound { .. } | RootError::NotDirectory { .. }) => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        for name in names {
            if let Some(id) = ObjectId::from_hex(&format!("{first}{name}"))
                && id.starts_with_nibbles(&nibbles)
            {
                found.push(id);
            }
        }
        for pack in &self.packs {
            found.extend(pack.ids_with_prefix(&nibbles, 4)?);
        }
        found.sort();
        found.dedup();
        match found.as_slice() {
            [] => Err(bad("no object has this name")),
            [only] => Ok(*only),
            _ => Err(bad("the abbreviated object name is ambiguous")),
        }
    }
}

impl BaseResolver for Odb {
    fn resolve_base(&self, id: &ObjectId, depth: usize) -> Result<RawObject, GitError> {
        let object =
            self.try_read_at_depth(id, depth)?.ok_or(GitError::MissingObject { id: *id })?;
        Ok(RawObject { kind: object.kind, data: object.data.clone() })
    }
}

#[cfg(test)]
mod tests {
    use super::Odb;
    use crate::git::error::GitError;
    use crate::git::id::{ObjectId, ObjectKind};
    use crate::git::limits::GitLimits;
    use crate::git::pack::builder::PackBuilder;
    use crate::root::WorkspaceRoot;

    fn repository_with_pack(pack: &[u8], index: &[u8]) -> tempfile::TempDir {
        let directory = tempfile::tempdir().unwrap();
        let packs = directory.path().join("objects/pack");
        std::fs::create_dir_all(&packs).unwrap();
        std::fs::write(packs.join("pack-test.pack"), pack).unwrap();
        std::fs::write(packs.join("pack-test.idx"), index).unwrap();
        directory
    }

    fn open(directory: &tempfile::TempDir) -> Odb {
        let root = WorkspaceRoot::open(directory.path()).unwrap();
        Odb::open(root, &GitLimits::default()).unwrap()
    }

    #[test]
    fn packed_objects_are_found_and_expanded_from_prefixes() {
        let mut builder = PackBuilder::default();
        builder.add_full(ObjectKind::Blob, b"hello pack");
        let id = ObjectId::hash_object(ObjectKind::Blob, b"hello pack");
        let (pack, index) = builder.finish();
        let directory = repository_with_pack(&pack, &index);
        let odb = open(&directory);
        assert_eq!(odb.pack_count(), 1);
        assert_eq!(odb.read(&id).unwrap().data, b"hello pack");
        assert!(odb.contains(&id).unwrap());
        assert_eq!(odb.expand(&id.to_hex()[..10]).unwrap(), id);
        assert!(odb.expand("abc").is_err());
        let missing = ObjectId::from_bytes([7; 20]);
        assert!(odb.try_read(&missing).unwrap().is_none());
        assert!(matches!(odb.read(&missing), Err(GitError::MissingObject { .. })));
    }

    #[test]
    fn a_packed_object_whose_content_does_not_match_its_name_is_refused() {
        let mut builder = PackBuilder::default();
        builder.add_full(ObjectKind::Blob, b"hello pack");
        let (pack, mut index) = builder.finish();
        let genuine = ObjectId::hash_object(ObjectKind::Blob, b"hello pack");
        let position = 8 + 1024 + 19;
        index[position] ^= 0xff;
        let mut forged_bytes = *genuine.as_bytes();
        forged_bytes[19] ^= 0xff;
        let forged = ObjectId::from_bytes(forged_bytes);
        let directory = repository_with_pack(&pack, &index);
        let odb = open(&directory);
        assert!(matches!(odb.read(&forged), Err(GitError::CorruptObject { .. })));
    }

    #[test]
    fn alternates_are_detected_and_never_followed() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(directory.path().join("objects/info")).unwrap();
        std::fs::write(directory.path().join("objects/info/alternates"), "/elsewhere/objects\n")
            .unwrap();
        let odb = open(&directory);
        assert!(odb.uses_alternates());
        assert_eq!(odb.pack_count(), 0);
    }

    #[test]
    fn an_index_without_its_pack_and_the_reverse_are_ignored() {
        let mut builder = PackBuilder::default();
        builder.add_full(ObjectKind::Blob, b"x");
        let (pack, index) = builder.finish();
        let directory = tempfile::tempdir().unwrap();
        let packs = directory.path().join("objects/pack");
        std::fs::create_dir_all(&packs).unwrap();
        std::fs::write(packs.join("pack-a.idx"), &index).unwrap();
        std::fs::write(packs.join("pack-b.pack"), &pack).unwrap();
        assert_eq!(open(&directory).pack_count(), 0);
    }

    #[test]
    fn too_many_packs_are_refused() {
        let mut builder = PackBuilder::default();
        builder.add_full(ObjectKind::Blob, b"x");
        let (pack, index) = builder.finish();
        let directory = tempfile::tempdir().unwrap();
        let packs = directory.path().join("objects/pack");
        std::fs::create_dir_all(&packs).unwrap();
        for number in 0..3 {
            std::fs::write(packs.join(format!("pack-{number}.idx")), &index).unwrap();
            std::fs::write(packs.join(format!("pack-{number}.pack")), &pack).unwrap();
        }
        let root = WorkspaceRoot::open(directory.path()).unwrap();
        let limits = GitLimits { max_packs: 2, ..GitLimits::default() };
        assert!(matches!(Odb::open(root, &limits), Err(GitError::LimitExceeded { .. })));
    }
}
