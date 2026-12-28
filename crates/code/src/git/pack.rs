use std::fs::File;
use std::io::{self, BufReader, Read};
use std::os::unix::fs::FileExt;

use flate2::bufread::ZlibDecoder;

use super::delta;
use super::error::GitError;
use super::id::{ID_BYTES, ObjectId, ObjectKind};
use super::limits::GitLimits;
use super::loose::RawObject;

const INDEX_MAGIC: [u8; 4] = [0xff, b't', b'O', b'c'];
const FANOUT_BYTES: u64 = 256 * 4;
const INDEX_HEADER_BYTES: u64 = 8 + FANOUT_BYTES;
const INDEX_HEADER_LEN: usize = 8 + 256 * 4;
const TRAILER_BYTES: u64 = 40;
const PACK_HEADER_BYTES: u64 = 12;
const PACK_HEADER_LEN: usize = 12;
const PACK_CHECKSUM_BYTES: u64 = 20;
const ENTRY_HEADER_READ: usize = 64;
const MAX_OFFSET_DELTA: u64 = 1 << 56;

#[derive(Debug)]
pub(crate) struct Pack {
    name: String,
    index: File,
    index_len: u64,
    count: u32,
    fanout: [u32; 256],
    data: File,
    data_len: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EntryKind {
    Object(ObjectKind),
    OffsetDelta(u64),
    ReferenceDelta(ObjectId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EntryHeader {
    kind: EntryKind,
    size: u64,
    data_offset: u64,
}

pub(crate) trait BaseResolver {
    fn resolve_base(&self, id: &ObjectId, depth: usize) -> Result<RawObject, GitError>;
}

struct PackReader<'a> {
    file: &'a File,
    position: u64,
    end: u64,
}

impl Read for PackReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.position >= self.end {
            return Ok(0);
        }
        let remaining = self.end - self.position;
        let wanted = usize::try_from(remaining).map_or(buffer.len(), |left| left.min(buffer.len()));
        let read = self.file.read_at(&mut buffer[..wanted], self.position)?;
        self.position += read as u64;
        Ok(read)
    }
}

fn corrupt(name: &str, reason: &'static str) -> GitError {
    GitError::CorruptFile { file: name.to_owned(), reason }
}

fn read_exact_at(file: &File, buffer: &mut [u8], offset: u64, name: &str) -> Result<(), GitError> {
    file.read_exact_at(buffer, offset).map_err(|source| {
        if source.kind() == io::ErrorKind::UnexpectedEof {
            corrupt(name, "unexpected end of file")
        } else {
            GitError::io(name, source)
        }
    })
}

impl Pack {
    pub(crate) fn open(name: &str, index: File, data: File) -> Result<Self, GitError> {
        let index_len = index.metadata().map_err(|source| GitError::io(name, source))?.len();
        let data_len = data.metadata().map_err(|source| GitError::io(name, source))?.len();
        if index_len < INDEX_HEADER_BYTES + TRAILER_BYTES {
            return Err(corrupt(name, "index too short"));
        }
        let mut header = [0_u8; INDEX_HEADER_LEN];
        read_exact_at(&index, &mut header, 0, name)?;
        if header[..4] != INDEX_MAGIC {
            return Err(GitError::Unsupported { feature: "pack index version 1" });
        }
        if u32::from_be_bytes([header[4], header[5], header[6], header[7]]) != 2 {
            return Err(GitError::Unsupported { feature: "a pack index version other than 2" });
        }
        let mut fanout = [0_u32; 256];
        let mut previous = 0_u32;
        for (slot, chunk) in fanout.iter_mut().zip(header[8..].as_chunks::<4>().0) {
            let value = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            if value < previous {
                return Err(corrupt(name, "index fan-out is not monotonic"));
            }
            *slot = value;
            previous = value;
        }
        let count = fanout[255];
        let minimum = INDEX_HEADER_BYTES + u64::from(count) * 28 + TRAILER_BYTES;
        if index_len < minimum {
            return Err(corrupt(name, "index is shorter than its object count needs"));
        }
        if data_len < PACK_HEADER_BYTES + PACK_CHECKSUM_BYTES {
            return Err(corrupt(name, "pack too short"));
        }
        let mut pack_header = [0_u8; PACK_HEADER_LEN];
        read_exact_at(&data, &mut pack_header, 0, name)?;
        if &pack_header[..4] != b"PACK" {
            return Err(corrupt(name, "pack has no signature"));
        }
        let version =
            u32::from_be_bytes([pack_header[4], pack_header[5], pack_header[6], pack_header[7]]);
        if version != 2 && version != 3 {
            return Err(GitError::Unsupported { feature: "a pack version other than 2 or 3" });
        }
        let objects =
            u32::from_be_bytes([pack_header[8], pack_header[9], pack_header[10], pack_header[11]]);
        if objects != count {
            return Err(corrupt(name, "pack and index disagree on the object count"));
        }
        Ok(Self { name: name.to_owned(), index, index_len, count, fanout, data, data_len })
    }

    fn id_at(&self, position: u32) -> Result<ObjectId, GitError> {
        let mut bytes = [0_u8; ID_BYTES];
        read_exact_at(
            &self.index,
            &mut bytes,
            INDEX_HEADER_BYTES + u64::from(position) * ID_BYTES as u64,
            &self.name,
        )?;
        Ok(ObjectId::from_bytes(bytes))
    }

    fn offset_at(&self, position: u32) -> Result<u64, GitError> {
        let table = INDEX_HEADER_BYTES + u64::from(self.count) * 24;
        let mut word = [0_u8; 4];
        read_exact_at(&self.index, &mut word, table + u64::from(position) * 4, &self.name)?;
        let value = u32::from_be_bytes(word);
        if value & 0x8000_0000 == 0 {
            return Ok(u64::from(value));
        }
        let slot = u64::from(value & 0x7fff_ffff);
        let large_table = INDEX_HEADER_BYTES + u64::from(self.count) * 28;
        let capacity = (self.index_len - large_table).saturating_sub(TRAILER_BYTES) / 8;
        if slot >= capacity {
            return Err(corrupt(&self.name, "large offset outside the index"));
        }
        let mut wide = [0_u8; 8];
        read_exact_at(&self.index, &mut wide, large_table + slot * 8, &self.name)?;
        Ok(u64::from_be_bytes(wide))
    }

    fn range_for(&self, first_byte: u8) -> (u32, u32) {
        let low = if first_byte == 0 { 0 } else { self.fanout[usize::from(first_byte) - 1] };
        (low, self.fanout[usize::from(first_byte)])
    }

    pub(crate) fn find(&self, id: &ObjectId) -> Result<Option<u64>, GitError> {
        let (mut low, mut high) = self.range_for(id.as_bytes()[0]);
        while low < high {
            let middle = low + (high - low) / 2;
            match self.id_at(middle)?.cmp(id) {
                std::cmp::Ordering::Less => low = middle + 1,
                std::cmp::Ordering::Greater => high = middle,
                std::cmp::Ordering::Equal => return self.offset_at(middle).map(Some),
            }
        }
        Ok(None)
    }

    pub(crate) fn ids_with_prefix(
        &self,
        nibbles: &[u8],
        limit: usize,
    ) -> Result<Vec<ObjectId>, GitError> {
        let Some(first) = nibbles.first() else {
            return Ok(Vec::new());
        };
        let second = nibbles.get(1).copied();
        let (low_byte, high_byte) = match second {
            Some(low_nibble) => {
                let byte = (first << 4) | low_nibble;
                (byte, byte)
            }
            None => (first << 4, (first << 4) | 0x0f),
        };
        let start = self.range_for(low_byte).0;
        let end = self.range_for(high_byte).1;
        let mut found = Vec::new();
        for position in start..end {
            let id = self.id_at(position)?;
            if id.starts_with_nibbles(nibbles) {
                found.push(id);
                if found.len() >= limit {
                    break;
                }
            }
        }
        Ok(found)
    }

    fn entry_header(&self, offset: u64) -> Result<EntryHeader, GitError> {
        if offset < PACK_HEADER_BYTES || offset >= self.data_len - PACK_CHECKSUM_BYTES {
            return Err(corrupt(&self.name, "object offset outside the pack"));
        }
        let mut buffer = [0_u8; ENTRY_HEADER_READ];
        let available = self
            .data
            .read_at(&mut buffer, offset)
            .map_err(|source| GitError::io(&self.name, source))?;
        let bytes = &buffer[..available];
        let truncated = || corrupt(&self.name, "truncated object header");
        let mut cursor = 0_usize;
        let first = *bytes.first().ok_or_else(truncated)?;
        cursor += 1;
        let type_bits = (first >> 4) & 0x07;
        let mut size = u64::from(first & 0x0f);
        let mut shift = 4_u32;
        let mut byte = first;
        while byte & 0x80 != 0 {
            byte = *bytes.get(cursor).ok_or_else(truncated)?;
            cursor += 1;
            if shift > 60 {
                return Err(corrupt(&self.name, "object size is too large"));
            }
            size |= u64::from(byte & 0x7f) << shift;
            shift += 7;
        }
        let kind = match type_bits {
            1 => EntryKind::Object(ObjectKind::Commit),
            2 => EntryKind::Object(ObjectKind::Tree),
            3 => EntryKind::Object(ObjectKind::Blob),
            4 => EntryKind::Object(ObjectKind::Tag),
            6 => {
                let mut byte = *bytes.get(cursor).ok_or_else(truncated)?;
                cursor += 1;
                let mut distance = u64::from(byte & 0x7f);
                while byte & 0x80 != 0 {
                    byte = *bytes.get(cursor).ok_or_else(truncated)?;
                    cursor += 1;
                    distance = ((distance + 1) << 7) | u64::from(byte & 0x7f);
                    if distance > MAX_OFFSET_DELTA {
                        return Err(corrupt(&self.name, "delta offset is too large"));
                    }
                }
                if distance == 0 || distance > offset {
                    return Err(corrupt(&self.name, "delta base outside the pack"));
                }
                EntryKind::OffsetDelta(offset - distance)
            }
            7 => {
                let end = cursor + ID_BYTES;
                let id =
                    bytes.get(cursor..end).and_then(ObjectId::from_slice).ok_or_else(truncated)?;
                cursor = end;
                EntryKind::ReferenceDelta(id)
            }
            _ => return Err(corrupt(&self.name, "unknown object type")),
        };
        Ok(EntryHeader { kind, size, data_offset: offset + cursor as u64 })
    }

    fn inflate(
        &self,
        header: &EntryHeader,
        id: &ObjectId,
        limits: &GitLimits,
    ) -> Result<Vec<u8>, GitError> {
        if header.size > limits.max_object_bytes {
            return Err(GitError::ObjectTooLarge { id: *id, limit: limits.max_object_bytes });
        }
        let reader = PackReader {
            file: &self.data,
            position: header.data_offset,
            end: self.data_len - PACK_CHECKSUM_BYTES,
        };
        let mut decoder = ZlibDecoder::new(BufReader::with_capacity(16 * 1024, reader));
        let mut output = Vec::with_capacity(usize::try_from(header.size.min(1 << 16)).unwrap_or(0));
        (&mut decoder).take(header.size).read_to_end(&mut output).map_err(|_| {
            GitError::CorruptObject { id: *id, reason: "invalid zlib stream in a pack" }
        })?;
        if output.len() as u64 != header.size {
            return Err(GitError::CorruptObject {
                id: *id,
                reason: "pack object is shorter than its header says",
            });
        }
        Ok(output)
    }

    pub(crate) fn read_at(
        &self,
        resolver: &dyn BaseResolver,
        id: &ObjectId,
        offset: u64,
        depth: usize,
        limits: &GitLimits,
    ) -> Result<RawObject, GitError> {
        let mut deltas: Vec<Vec<u8>> = Vec::new();
        let mut current = offset;
        let (kind, mut data) = loop {
            let header = self.entry_header(current)?;
            match header.kind {
                EntryKind::Object(kind) => {
                    break (kind, self.inflate(&header, id, limits)?);
                }
                EntryKind::OffsetDelta(base) => {
                    deltas.push(self.inflate(&header, id, limits)?);
                    current = base;
                }
                EntryKind::ReferenceDelta(base) => {
                    deltas.push(self.inflate(&header, id, limits)?);
                    let base_object = resolver.resolve_base(&base, depth + 1)?;
                    break (base_object.kind, base_object.data);
                }
            }
            if deltas.len() > limits.max_delta_depth {
                return Err(GitError::LimitExceeded {
                    what: "delta chain length",
                    limit: limits.max_delta_depth as u64,
                });
            }
        };
        for step in deltas.iter().rev() {
            data = delta::apply(&data, step, limits.max_object_bytes)
                .map_err(|reason| GitError::CorruptObject { id: *id, reason })?;
        }
        Ok(RawObject { kind, data })
    }
}

#[cfg(test)]
pub(crate) mod builder {
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use sha1::{Digest, Sha1};

    use crate::git::id::{ObjectId, ObjectKind};

    #[derive(Default)]
    pub(crate) struct PackBuilder {
        pub(crate) data: Vec<u8>,
        pub(crate) entries: Vec<(ObjectId, u64)>,
    }

    fn compress(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    fn header(type_bits: u8, mut size: u64) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut first = (type_bits << 4) | (size & 0x0f) as u8;
        size >>= 4;
        while size > 0 {
            bytes.push(first | 0x80);
            first = (size & 0x7f) as u8;
            size >>= 7;
        }
        bytes.push(first);
        bytes
    }

    fn offset_encoding(mut distance: u64) -> Vec<u8> {
        let mut bytes = vec![(distance & 0x7f) as u8];
        distance >>= 7;
        while distance > 0 {
            distance -= 1;
            bytes.push(0x80 | (distance & 0x7f) as u8);
            distance >>= 7;
        }
        bytes.reverse();
        bytes
    }

    fn varint(mut value: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        loop {
            let low = u8::try_from(value & 0x7f).unwrap();
            value >>= 7;
            if value == 0 {
                bytes.push(low);
                return bytes;
            }
            bytes.push(low | 0x80);
        }
    }

    pub(crate) fn make_delta(base: &[u8], target: &[u8]) -> Vec<u8> {
        let shared =
            base.iter().zip(target).take_while(|(left, right)| left == right).count().min(0xffff);
        let mut delta = varint(base.len());
        delta.extend(varint(target.len()));
        if shared > 0 {
            delta.push(0x80 | 0x10 | 0x20);
            delta.push(u8::try_from(shared & 0xff).unwrap());
            delta.push(u8::try_from(shared >> 8).unwrap());
        }
        for chunk in target[shared..].chunks(127) {
            delta.push(u8::try_from(chunk.len()).unwrap());
            delta.extend_from_slice(chunk);
        }
        delta
    }

    impl PackBuilder {
        fn start(&mut self) -> u64 {
            if self.data.is_empty() {
                self.data.extend_from_slice(b"PACK\0\0\0\x02\0\0\0\0");
            }
            self.data.len() as u64
        }

        pub(crate) fn add_full(&mut self, kind: ObjectKind, content: &[u8]) -> u64 {
            let offset = self.start();
            let type_bits = match kind {
                ObjectKind::Commit => 1,
                ObjectKind::Tree => 2,
                ObjectKind::Blob => 3,
                ObjectKind::Tag => 4,
            };
            self.data.extend(header(type_bits, content.len() as u64));
            self.data.extend(compress(content));
            self.entries.push((ObjectId::hash_object(kind, content), offset));
            offset
        }

        pub(crate) fn add_offset_delta(
            &mut self,
            kind: ObjectKind,
            base_offset: u64,
            base: &[u8],
            target: &[u8],
        ) -> u64 {
            let offset = self.start();
            let delta = make_delta(base, target);
            self.data.extend(header(6, delta.len() as u64));
            self.data.extend(offset_encoding(offset - base_offset));
            self.data.extend(compress(&delta));
            self.entries.push((ObjectId::hash_object(kind, target), offset));
            offset
        }

        pub(crate) fn add_reference_delta(
            &mut self,
            kind: ObjectKind,
            base_id: &ObjectId,
            base: &[u8],
            target: &[u8],
        ) -> u64 {
            let offset = self.start();
            let delta = make_delta(base, target);
            self.data.extend(header(7, delta.len() as u64));
            self.data.extend_from_slice(base_id.as_bytes());
            self.data.extend(compress(&delta));
            self.entries.push((ObjectId::hash_object(kind, target), offset));
            offset
        }

        pub(crate) fn finish(mut self) -> (Vec<u8>, Vec<u8>) {
            self.start();
            let count = u32::try_from(self.entries.len()).unwrap();
            self.data[8..12].copy_from_slice(&count.to_be_bytes());
            let checksum = Sha1::digest(&self.data);
            self.data.extend_from_slice(checksum.as_slice());
            let mut entries = self.entries.clone();
            entries.sort();
            let mut index = vec![0xff, b't', b'O', b'c', 0, 0, 0, 2];
            let mut fanout = [0_u32; 256];
            for (id, _) in &entries {
                for slot in &mut fanout[usize::from(id.as_bytes()[0])..] {
                    *slot += 1;
                }
            }
            for value in fanout {
                index.extend_from_slice(&value.to_be_bytes());
            }
            for (id, _) in &entries {
                index.extend_from_slice(id.as_bytes());
            }
            for _ in &entries {
                index.extend_from_slice(&0_u32.to_be_bytes());
            }
            let mut large = Vec::new();
            for (_, offset) in &entries {
                if *offset >= 0x8000_0000 {
                    index.extend_from_slice(
                        &(0x8000_0000 | u32::try_from(large.len()).unwrap()).to_be_bytes(),
                    );
                    large.push(*offset);
                } else {
                    index.extend_from_slice(&u32::try_from(*offset).unwrap().to_be_bytes());
                }
            }
            for offset in large {
                index.extend_from_slice(&offset.to_be_bytes());
            }
            index.extend_from_slice(checksum.as_slice());
            let index_checksum = Sha1::digest(&index);
            index.extend_from_slice(index_checksum.as_slice());
            (self.data, index)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;

    use tempfile::TempDir;

    use super::builder::PackBuilder;
    use super::{BaseResolver, Pack};
    use crate::git::error::GitError;
    use crate::git::id::{ObjectId, ObjectKind};
    use crate::git::limits::GitLimits;
    use crate::git::loose::RawObject;

    struct NoBases;

    impl BaseResolver for NoBases {
        fn resolve_base(&self, id: &ObjectId, _depth: usize) -> Result<RawObject, GitError> {
            Err(GitError::MissingObject { id: *id })
        }
    }

    fn open(directory: &TempDir, data: &[u8], index: &[u8]) -> Result<Pack, GitError> {
        std::fs::write(directory.path().join("p.pack"), data).unwrap();
        std::fs::write(directory.path().join("p.idx"), index).unwrap();
        Pack::open(
            "p",
            File::open(directory.path().join("p.idx")).unwrap(),
            File::open(directory.path().join("p.pack")).unwrap(),
        )
    }

    fn read(pack: &Pack, id: &ObjectId) -> RawObject {
        let offset = pack.find(id).unwrap().expect("object in the pack");
        pack.read_at(&NoBases, id, offset, 0, &GitLimits::default()).unwrap()
    }

    #[test]
    fn full_objects_and_delta_chains_are_found_and_rebuilt() {
        let directory = TempDir::new().unwrap();
        let first = b"line one\nline two\nline three\n".to_vec();
        let second = b"line one\nline two\nline three\nline four\n".to_vec();
        let third = b"line one\nline two changed\nline three\nline four\n".to_vec();
        let mut builder = PackBuilder::default();
        let base = builder.add_full(ObjectKind::Blob, &first);
        let one = builder.add_offset_delta(ObjectKind::Blob, base, &first, &second);
        builder.add_offset_delta(ObjectKind::Blob, one, &second, &third);
        let other = builder.add_full(ObjectKind::Tree, b"");
        assert!(other > base);
        let (data, index) = builder.finish();
        let pack = open(&directory, &data, &index).unwrap();
        assert_eq!(pack.count, 4);
        for (kind, content) in
            [(ObjectKind::Blob, &first), (ObjectKind::Blob, &second), (ObjectKind::Blob, &third)]
        {
            let id = ObjectId::hash_object(kind, content);
            assert_eq!(read(&pack, &id), RawObject { kind, data: content.clone() });
        }
        assert_eq!(pack.find(&ObjectId::from_bytes([9; 20])).unwrap(), None);
    }

    #[test]
    fn a_reference_delta_asks_the_resolver_for_its_base() {
        struct OneBase(ObjectId, Vec<u8>);

        impl BaseResolver for OneBase {
            fn resolve_base(&self, id: &ObjectId, _depth: usize) -> Result<RawObject, GitError> {
                assert_eq!(*id, self.0);
                Ok(RawObject { kind: ObjectKind::Blob, data: self.1.clone() })
            }
        }

        let directory = TempDir::new().unwrap();
        let base = b"shared base content here".to_vec();
        let target = b"shared base content here plus more".to_vec();
        let base_id = ObjectId::hash_object(ObjectKind::Blob, &base);
        let mut builder = PackBuilder::default();
        builder.add_reference_delta(ObjectKind::Blob, &base_id, &base, &target);
        let (data, index) = builder.finish();
        let pack = open(&directory, &data, &index).unwrap();
        let id = ObjectId::hash_object(ObjectKind::Blob, &target);
        let offset = pack.find(&id).unwrap().unwrap();
        let object =
            pack.read_at(&OneBase(base_id, base), &id, offset, 0, &GitLimits::default()).unwrap();
        assert_eq!(object.data, target);
        assert!(matches!(
            pack.read_at(&NoBases, &id, offset, 0, &GitLimits::default()),
            Err(GitError::MissingObject { .. })
        ));
    }

    #[test]
    fn prefixes_list_the_matching_objects() {
        let directory = TempDir::new().unwrap();
        let mut builder = PackBuilder::default();
        let mut ids = Vec::new();
        for number in 0..40_u32 {
            let content = format!("object number {number}");
            builder.add_full(ObjectKind::Blob, content.as_bytes());
            ids.push(ObjectId::hash_object(ObjectKind::Blob, content.as_bytes()));
        }
        let (data, index) = builder.finish();
        let pack = open(&directory, &data, &index).unwrap();
        let target = ids[7];
        let hex = target.to_hex();
        let nibbles: Vec<u8> =
            hex.bytes().take(6).map(|byte| crate::git::id::hex_value(byte).unwrap()).collect();
        assert_eq!(pack.ids_with_prefix(&nibbles, 10).unwrap(), vec![target]);
        let one: Vec<u8> = nibbles[..1].to_vec();
        let expected = ids.iter().filter(|id| id.starts_with_nibbles(&one)).count();
        assert_eq!(pack.ids_with_prefix(&one, 100).unwrap().len(), expected);
        assert_eq!(pack.ids_with_prefix(&[], 10).unwrap(), Vec::new());
    }

    #[test]
    fn damaged_packs_are_rejected_without_panicking() {
        let directory = TempDir::new().unwrap();
        let mut builder = PackBuilder::default();
        let content = vec![b'a'; 5000];
        builder.add_full(ObjectKind::Blob, &content);
        let (data, index) = builder.finish();
        assert!(open(&directory, &data, &index).is_ok());
        assert!(matches!(open(&directory, &data[..20], &index), Err(GitError::CorruptFile { .. })));
        assert!(matches!(
            open(&directory, &data, &index[..100]),
            Err(GitError::CorruptFile { .. })
        ));
        let mut wrong_count = data.clone();
        wrong_count[11] = 9;
        assert!(matches!(
            open(&directory, &wrong_count, &index),
            Err(GitError::CorruptFile { .. })
        ));
        let mut no_signature = data.clone();
        no_signature[0] = b'X';
        assert!(matches!(
            open(&directory, &no_signature, &index),
            Err(GitError::CorruptFile { .. })
        ));
        let mut version_one = index.clone();
        version_one[..4].copy_from_slice(&[0, 0, 0, 1]);
        assert!(matches!(open(&directory, &data, &version_one), Err(GitError::Unsupported { .. })));
        let mut broken_fanout = index.clone();
        broken_fanout[8 + 4 * 10 + 3] = 5;
        assert!(open(&directory, &data, &broken_fanout).is_err());
    }

    #[test]
    fn flipped_bytes_in_the_pack_give_errors_and_never_panics() {
        let directory = TempDir::new().unwrap();
        let first = b"alpha\nbeta\ngamma\n".repeat(20);
        let second = [first.clone(), b"delta\n".to_vec()].concat();
        let mut builder = PackBuilder::default();
        let base = builder.add_full(ObjectKind::Blob, &first);
        builder.add_offset_delta(ObjectKind::Blob, base, &first, &second);
        let (data, index) = builder.finish();
        let limits = GitLimits::default();
        let ids = [
            ObjectId::hash_object(ObjectKind::Blob, &first),
            ObjectId::hash_object(ObjectKind::Blob, &second),
        ];
        let mut state = 0x1234_5678_9abc_def0_u64;
        for _ in 0..600 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let mut damaged = data.clone();
            let position = 12 + usize::try_from(state % 1_000_003).unwrap() % (damaged.len() - 12);
            damaged[position] ^= u8::try_from((state >> 32) & 0xff).unwrap() | 1;
            let Ok(pack) = open(&directory, &damaged, &index) else {
                continue;
            };
            for id in &ids {
                if let Ok(Some(offset)) = pack.find(id) {
                    let _ = pack.read_at(&NoBases, id, offset, 0, &limits);
                }
            }
        }
    }

    #[test]
    fn an_object_larger_than_the_limit_is_refused() {
        let directory = TempDir::new().unwrap();
        let content = vec![b'z'; 10_000];
        let mut builder = PackBuilder::default();
        builder.add_full(ObjectKind::Blob, &content);
        let (data, index) = builder.finish();
        let pack = open(&directory, &data, &index).unwrap();
        let id = ObjectId::hash_object(ObjectKind::Blob, &content);
        let offset = pack.find(&id).unwrap().unwrap();
        let limits = GitLimits { max_object_bytes: 100, ..GitLimits::default() };
        assert!(matches!(
            pack.read_at(&NoBases, &id, offset, 0, &limits),
            Err(GitError::ObjectTooLarge { limit: 100, .. })
        ));
    }
}
