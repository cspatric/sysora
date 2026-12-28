use sha1::{Digest, Sha1};

use super::error::GitError;
use super::id::{ID_BYTES, ObjectId};

const HEADER_BYTES: usize = 12;
const CHECKSUM_BYTES: usize = 20;
const MIN_ENTRY_BYTES: usize = 62;
const EXTENDED_FLAG: u16 = 0x4000;
const SKIP_WORKTREE: u16 = 0x4000;
const INTENT_TO_ADD: u16 = 0x2000;
const MAX_VARINT_BYTES: usize = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IndexEntry {
    pub path: Vec<u8>,
    pub mode: u32,
    pub id: ObjectId,
    pub stage: u8,
    pub size: u32,
    pub mtime_seconds: u32,
    pub mtime_nanos: u32,
    pub skip_worktree: bool,
    pub intent_to_add: bool,
}

struct Reader<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], &'static str> {
        let end = self.position.checked_add(count).ok_or("entry length overflow")?;
        let slice = self.data.get(self.position..end).ok_or("truncated data")?;
        self.position = end;
        Ok(slice)
    }

    fn u16(&mut self) -> Result<u16, &'static str> {
        let bytes = self.take(2)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn u32(&mut self) -> Result<u32, &'static str> {
        let bytes = self.take(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn byte(&mut self) -> Result<u8, &'static str> {
        Ok(self.take(1)?[0])
    }

    fn until_nul(&mut self) -> Result<&'a [u8], &'static str> {
        let rest = self.data.get(self.position..).ok_or("truncated data")?;
        let length = rest.iter().position(|byte| *byte == 0).ok_or("unterminated name")?;
        self.position += length;
        Ok(&rest[..length])
    }

    fn offset(&mut self) -> Result<usize, &'static str> {
        let mut byte = self.byte()?;
        let mut value = usize::from(byte & 0x7f);
        let mut count = 1;
        while byte & 0x80 != 0 {
            count += 1;
            if count > MAX_VARINT_BYTES {
                return Err("name offset is too long");
            }
            byte = self.byte()?;
            value = value
                .checked_add(1)
                .and_then(|value| value.checked_mul(128))
                .ok_or("name offset overflow")?
                | usize::from(byte & 0x7f);
        }
        Ok(value)
    }
}

pub(crate) fn parse_index(bytes: &[u8], max_entries: usize) -> Result<Vec<IndexEntry>, GitError> {
    let corrupt = |reason| GitError::CorruptFile { file: "index".to_owned(), reason };
    if bytes.len() < HEADER_BYTES + CHECKSUM_BYTES {
        return Err(corrupt("shorter than the header and checksum"));
    }
    let (body, checksum) = bytes.split_at(bytes.len() - CHECKSUM_BYTES);
    if Sha1::digest(body).as_slice() != checksum {
        return Err(corrupt("the checksum does not match"));
    }
    let mut reader = Reader { data: body, position: 0 };
    if reader.take(4).map_err(corrupt)? != b"DIRC" {
        return Err(corrupt("bad signature"));
    }
    let version = reader.u32().map_err(corrupt)?;
    if !(2..=4).contains(&version) {
        return Err(GitError::Unsupported { feature: "an index version other than 2, 3 or 4" });
    }
    let count = usize::try_from(reader.u32().map_err(corrupt)?)
        .map_err(|_| corrupt("entry count overflow"))?;
    if count > max_entries {
        return Err(GitError::LimitExceeded { what: "index entries", limit: max_entries as u64 });
    }
    let mut entries = Vec::with_capacity(count.min(body.len() / MIN_ENTRY_BYTES));
    let mut previous: Vec<u8> = Vec::new();
    for _ in 0..count {
        let start = reader.position;
        reader.take(8).map_err(corrupt)?;
        let mtime_seconds = reader.u32().map_err(corrupt)?;
        let mtime_nanos = reader.u32().map_err(corrupt)?;
        reader.take(8).map_err(corrupt)?;
        let mode = reader.u32().map_err(corrupt)?;
        reader.take(8).map_err(corrupt)?;
        let size = reader.u32().map_err(corrupt)?;
        let id = ObjectId::from_slice(reader.take(ID_BYTES).map_err(corrupt)?)
            .ok_or_else(|| corrupt("bad object name"))?;
        let flags = reader.u16().map_err(corrupt)?;
        let mut extended = 0;
        if flags & EXTENDED_FLAG != 0 {
            if version < 3 {
                return Err(corrupt("extended flags in a version 2 index"));
            }
            extended = reader.u16().map_err(corrupt)?;
        }
        let path = if version == 4 {
            let strip = reader.offset().map_err(corrupt)?;
            let keep =
                previous.len().checked_sub(strip).ok_or_else(|| corrupt("bad name prefix"))?;
            let suffix = reader.until_nul().map_err(corrupt)?;
            reader.take(1).map_err(corrupt)?;
            let mut path = previous[..keep].to_vec();
            path.extend_from_slice(suffix);
            previous.clone_from(&path);
            path
        } else {
            let declared = usize::from(flags & 0x0fff);
            let path = if declared < 0x0fff {
                reader.take(declared).map_err(corrupt)?.to_vec()
            } else {
                reader.until_nul().map_err(corrupt)?.to_vec()
            };
            let padding = 8 - (reader.position - start) % 8;
            reader.take(padding).map_err(corrupt)?;
            path
        };
        entries.push(IndexEntry {
            path,
            mode,
            id,
            stage: u8::try_from((flags >> 12) & 3).unwrap_or(0),
            size,
            mtime_seconds,
            mtime_nanos,
            skip_worktree: extended & SKIP_WORKTREE != 0,
            intent_to_add: extended & INTENT_TO_ADD != 0,
        });
    }
    while reader.position < body.len() {
        let signature = reader.take(4).map_err(corrupt)?;
        let length = usize::try_from(reader.u32().map_err(corrupt)?)
            .map_err(|_| corrupt("extension size overflow"))?;
        reader.take(length).map_err(corrupt)?;
        if !signature[0].is_ascii_uppercase() {
            return Err(GitError::Unsupported { feature: "a required index extension" });
        }
    }
    Ok(entries)
}

#[cfg(test)]
pub(crate) fn write_index_v2(entries: &[(&str, u32, ObjectId, u32, u32)]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(b"DIRC");
    body.extend_from_slice(&2_u32.to_be_bytes());
    body.extend_from_slice(&u32::try_from(entries.len()).unwrap().to_be_bytes());
    for (path, mode, id, size, mtime) in entries {
        let start = body.len();
        body.extend_from_slice(&[0; 8]);
        body.extend_from_slice(&mtime.to_be_bytes());
        body.extend_from_slice(&0_u32.to_be_bytes());
        body.extend_from_slice(&[0; 8]);
        body.extend_from_slice(&mode.to_be_bytes());
        body.extend_from_slice(&[0; 8]);
        body.extend_from_slice(&size.to_be_bytes());
        body.extend_from_slice(id.as_bytes());
        body.extend_from_slice(&u16::try_from(path.len().min(0xfff)).unwrap().to_be_bytes());
        body.extend_from_slice(path.as_bytes());
        let padding = 8 - (body.len() - start) % 8;
        body.extend(std::iter::repeat_n(0, padding));
    }
    let checksum = Sha1::digest(&body);
    body.extend_from_slice(checksum.as_slice());
    body
}

#[cfg(test)]
mod tests {
    use super::{parse_index, write_index_v2};
    use crate::git::error::GitError;
    use crate::git::id::ObjectId;

    fn id(byte: u8) -> ObjectId {
        ObjectId::from_bytes([byte; 20])
    }

    #[test]
    fn a_version_two_index_is_read_back() {
        let bytes = write_index_v2(&[
            ("a.txt", 0o100_644, id(1), 5, 100),
            ("dir/bin", 0o100_755, id(2), 9, 200),
        ]);
        let entries = parse_index(&bytes, 10).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].path, b"a.txt");
        assert_eq!(entries[1].path, b"dir/bin");
        assert_eq!(entries[1].mode, 0o100_755);
        assert_eq!(entries[1].id, id(2));
        assert_eq!(entries[1].size, 9);
        assert_eq!(entries[1].mtime_seconds, 200);
    }

    #[test]
    fn a_damaged_checksum_is_reported_not_trusted() {
        let mut bytes = write_index_v2(&[("a", 0o100_644, id(1), 1, 1)]);
        bytes[20] ^= 0xff;
        assert!(matches!(parse_index(&bytes, 10), Err(GitError::CorruptFile { .. })));
    }

    #[test]
    fn the_entry_count_is_bounded_before_allocating() {
        let bytes = write_index_v2(&[("a", 0o100_644, id(1), 1, 1), ("b", 0o100_644, id(1), 1, 1)]);
        assert!(matches!(parse_index(&bytes, 1), Err(GitError::LimitExceeded { .. })));
    }

    #[test]
    fn truncations_and_random_damage_never_panic() {
        let bytes = write_index_v2(&[
            ("a.txt", 0o100_644, id(1), 5, 100),
            ("dir/b.txt", 0o100_644, id(2), 6, 100),
        ]);
        for length in 0..bytes.len() {
            let _ = parse_index(&bytes[..length], 100);
        }
        let mut state = 0x9e37_79b9_u32;
        for _ in 0..2000 {
            let mut copy = bytes.clone();
            for _ in 0..3 {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                let position = state as usize % (copy.len() - 20);
                copy[position] ^= u8::try_from((state >> 8) & 0xff).unwrap();
            }
            let digest = {
                use sha1::{Digest, Sha1};
                let body_length = copy.len() - 20;
                Sha1::digest(&copy[..body_length])
            };
            let body_length = copy.len() - 20;
            copy[body_length..].copy_from_slice(digest.as_slice());
            let _ = parse_index(&copy, 100);
        }
    }

    #[test]
    fn an_unknown_version_and_required_extensions_are_unsupported() {
        let mut bytes = write_index_v2(&[]);
        bytes[7] = 9;
        let body_length = bytes.len() - 20;
        let digest = {
            use sha1::{Digest, Sha1};
            Sha1::digest(&bytes[..body_length])
        };
        bytes[body_length..].copy_from_slice(digest.as_slice());
        assert!(matches!(parse_index(&bytes, 10), Err(GitError::Unsupported { .. })));
    }
}
