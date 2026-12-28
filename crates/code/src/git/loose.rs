use std::io::{BufReader, Read};

use flate2::bufread::ZlibDecoder;

use super::error::GitError;
use super::id::{ObjectId, ObjectKind};
use super::limits::GitLimits;
use crate::root::{RootError, WorkspaceRoot};

const HEADER_ALLOWANCE: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawObject {
    pub kind: ObjectKind,
    pub data: Vec<u8>,
}

pub(crate) fn read_loose(
    root: &WorkspaceRoot,
    id: &ObjectId,
    limits: &GitLimits,
) -> Result<Option<RawObject>, GitError> {
    let hex = id.to_hex();
    let components = ["objects", &hex[..2], &hex[2..]];
    let file = match root.open_file_of(&components) {
        Ok(file) => file,
        Err(RootError::NotFound { .. } | RootError::NotDirectory { .. }) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let corrupt = |reason| GitError::CorruptObject { id: *id, reason };
    let cap = limits.max_object_bytes.saturating_add(HEADER_ALLOWANCE as u64);
    let mut inflated = Vec::new();
    ZlibDecoder::new(BufReader::new(file))
        .take(cap.saturating_add(1))
        .read_to_end(&mut inflated)
        .map_err(|_| corrupt("invalid zlib stream"))?;
    if inflated.len() as u64 > cap {
        return Err(GitError::ObjectTooLarge { id: *id, limit: limits.max_object_bytes });
    }
    let nul = inflated
        .iter()
        .take(HEADER_ALLOWANCE)
        .position(|byte| *byte == 0)
        .ok_or_else(|| corrupt("no object header"))?;
    let (kind, size) =
        parse_header(&inflated[..nul]).ok_or_else(|| corrupt("bad object header"))?;
    if size != (inflated.len() - nul - 1) as u64 {
        return Err(corrupt("object size does not match its header"));
    }
    if size > limits.max_object_bytes {
        return Err(GitError::ObjectTooLarge { id: *id, limit: limits.max_object_bytes });
    }
    inflated.drain(..=nul);
    if limits.verify_loose_objects && ObjectId::hash_object(kind, &inflated) != *id {
        return Err(corrupt("content does not match the object name"));
    }
    Ok(Some(RawObject { kind, data: inflated }))
}

fn parse_header(header: &[u8]) -> Option<(ObjectKind, u64)> {
    let space = header.iter().position(|byte| *byte == b' ')?;
    let kind = ObjectKind::parse(&header[..space])?;
    let digits = &header[space + 1..];
    if digits.is_empty() || digits.len() > 19 || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let size = std::str::from_utf8(digits).ok()?.parse().ok()?;
    Some((kind, size))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use tempfile::TempDir;

    use super::{RawObject, read_loose};
    use crate::git::error::GitError;
    use crate::git::id::{ObjectId, ObjectKind};
    use crate::git::limits::GitLimits;
    use crate::root::WorkspaceRoot;

    fn compress(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    fn store(directory: &TempDir, id: &ObjectId, raw: &[u8]) {
        let hex = id.to_hex();
        let folder = directory.path().join("objects").join(&hex[..2]);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(&hex[2..]), compress(raw)).unwrap();
    }

    fn framed(kind: &str, data: &[u8]) -> Vec<u8> {
        let mut raw = format!("{kind} {}\0", data.len()).into_bytes();
        raw.extend_from_slice(data);
        raw
    }

    #[test]
    fn a_loose_object_is_inflated_and_verified() {
        let directory = TempDir::new().unwrap();
        let id = ObjectId::hash_object(ObjectKind::Blob, b"hello\n");
        store(&directory, &id, &framed("blob", b"hello\n"));
        let root = WorkspaceRoot::open(directory.path()).unwrap();
        let object = read_loose(&root, &id, &GitLimits::default()).unwrap().unwrap();
        assert_eq!(object, RawObject { kind: ObjectKind::Blob, data: b"hello\n".to_vec() });
        let missing = ObjectId::from_bytes([1; 20]);
        assert_eq!(read_loose(&root, &missing, &GitLimits::default()).unwrap(), None);
    }

    #[test]
    fn corrupt_objects_are_reported_with_the_reason() {
        let directory = TempDir::new().unwrap();
        let root = WorkspaceRoot::open(directory.path()).unwrap();
        let limits = GitLimits::default();
        let id = ObjectId::from_bytes([2; 20]);
        let cases: [(&[u8], &str); 5] = [
            (b"blob 5\0abc", "object size does not match its header"),
            (b"blob 3\0abc", "content does not match the object name"),
            (b"nonsense 3\0abc", "bad object header"),
            (b"blob x\0abc", "bad object header"),
            (b"blob 3 abc", "no object header"),
        ];
        for (raw, expected) in cases {
            store(&directory, &id, raw);
            match read_loose(&root, &id, &limits) {
                Err(GitError::CorruptObject { reason, .. }) => assert_eq!(reason, expected),
                other => panic!("{raw:?}: {other:?}"),
            }
        }
        let hex = id.to_hex();
        fs::write(directory.path().join("objects").join(&hex[..2]).join(&hex[2..]), b"not zlib")
            .unwrap();
        assert!(matches!(
            read_loose(&root, &id, &limits),
            Err(GitError::CorruptObject { reason: "invalid zlib stream", .. })
        ));
    }

    #[test]
    fn a_decompression_bomb_is_stopped_at_the_object_limit() {
        let directory = TempDir::new().unwrap();
        let root = WorkspaceRoot::open(directory.path()).unwrap();
        let big = vec![0_u8; 200_000];
        let id = ObjectId::hash_object(ObjectKind::Blob, &big);
        store(&directory, &id, &framed("blob", &big));
        let limits = GitLimits { max_object_bytes: 1000, ..GitLimits::default() };
        assert!(matches!(
            read_loose(&root, &id, &limits),
            Err(GitError::ObjectTooLarge { limit: 1000, .. })
        ));
        assert!(read_loose(&root, &id, &GitLimits::default()).unwrap().is_some());
    }

    #[test]
    fn verification_can_be_turned_off_for_trusted_stores() {
        let directory = TempDir::new().unwrap();
        let root = WorkspaceRoot::open(directory.path()).unwrap();
        let id = ObjectId::from_bytes([3; 20]);
        store(&directory, &id, &framed("blob", b"abc"));
        let limits = GitLimits { verify_loose_objects: false, ..GitLimits::default() };
        assert!(read_loose(&root, &id, &limits).unwrap().is_some());
    }
}
