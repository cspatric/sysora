use std::fmt;

use serde::{Serialize, Serializer};
use sha1::{Digest, Sha1};

pub const ID_BYTES: usize = 20;
pub const ID_HEX_LENGTH: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ObjectKind {
    Commit,
    Tree,
    Blob,
    Tag,
}

impl ObjectKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Commit => "commit",
            Self::Tree => "tree",
            Self::Blob => "blob",
            Self::Tag => "tag",
        }
    }

    pub fn parse(text: &[u8]) -> Option<Self> {
        match text {
            b"commit" => Some(Self::Commit),
            b"tree" => Some(Self::Tree),
            b"blob" => Some(Self::Blob),
            b"tag" => Some(Self::Tag),
            _ => None,
        }
    }
}

impl fmt::Display for ObjectKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ObjectId([u8; ID_BYTES]);

impl ObjectId {
    pub const fn from_bytes(bytes: [u8; ID_BYTES]) -> Self {
        Self(bytes)
    }

    pub fn from_slice(bytes: &[u8]) -> Option<Self> {
        <[u8; ID_BYTES]>::try_from(bytes).ok().map(Self)
    }

    pub fn from_hex(text: &str) -> Option<Self> {
        if text.len() != ID_HEX_LENGTH {
            return None;
        }
        let mut bytes = [0_u8; ID_BYTES];
        let (pairs, _) = text.as_bytes().as_chunks::<2>();
        for (index, pair) in pairs.iter().enumerate() {
            bytes[index] = (hex_value(pair[0])? << 4) | hex_value(pair[1])?;
        }
        Some(Self(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; ID_BYTES] {
        &self.0
    }

    pub fn to_hex(&self) -> String {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let mut text = String::with_capacity(ID_HEX_LENGTH);
        for byte in self.0 {
            text.push(char::from(DIGITS[usize::from(byte >> 4)]));
            text.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
        }
        text
    }

    pub fn short(&self) -> String {
        self.to_hex()[..7].to_owned()
    }

    pub fn hash_object(kind: ObjectKind, data: &[u8]) -> Self {
        let mut hasher = Sha1::new();
        hasher.update(kind.as_str().as_bytes());
        hasher.update(b" ");
        hasher.update(data.len().to_string().as_bytes());
        hasher.update([0]);
        hasher.update(data);
        let digest = hasher.finalize();
        let mut bytes = [0_u8; ID_BYTES];
        bytes.copy_from_slice(digest.as_slice());
        Self(bytes)
    }

    pub fn starts_with_nibbles(&self, nibbles: &[u8]) -> bool {
        nibbles.iter().enumerate().all(|(index, nibble)| {
            let byte = self.0[index / 2];
            let found = if index % 2 == 0 { byte >> 4 } else { byte & 0x0f };
            found == *nibble
        })
    }
}

pub fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

impl fmt::Display for ObjectId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.to_hex())
    }
}

impl fmt::Debug for ObjectId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "ObjectId({})", self.to_hex())
    }
}

impl Serialize for ObjectKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl Serialize for ObjectId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

#[cfg(test)]
mod tests {
    use super::{ObjectId, ObjectKind, hex_value};

    #[test]
    fn hashing_matches_the_known_empty_objects() {
        assert_eq!(
            ObjectId::hash_object(ObjectKind::Blob, b"").to_hex(),
            "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391"
        );
        assert_eq!(
            ObjectId::hash_object(ObjectKind::Tree, b"").to_hex(),
            "4b825dc642cb6eb9a060e54bf8d69288fbee4904"
        );
        assert_eq!(
            ObjectId::hash_object(ObjectKind::Blob, b"hello\n").to_hex(),
            "ce013625030ba8dba906f756967f9e9ca394464a"
        );
    }

    #[test]
    fn hex_round_trips_and_rejects_malformed_text() {
        let id = ObjectId::hash_object(ObjectKind::Blob, b"x");
        assert_eq!(ObjectId::from_hex(&id.to_hex()), Some(id));
        assert_eq!(ObjectId::from_hex(&id.to_hex().to_uppercase()), Some(id));
        assert_eq!(ObjectId::from_hex(&id.to_hex()[1..]), None);
        assert_eq!(ObjectId::from_hex(&format!("{}0", id.to_hex())), None);
        assert_eq!(ObjectId::from_hex(&"g".repeat(40)), None);
        assert_eq!(ObjectId::from_hex(""), None);
        assert_eq!(ObjectId::from_slice(&[1; 19]), None);
        assert_eq!(ObjectId::from_slice(&[1; 20]).unwrap().as_bytes(), &[1; 20]);
    }

    #[test]
    fn nibble_prefixes_match_the_start_of_the_id() {
        let id = ObjectId::from_hex("ce013625030ba8dba906f756967f9e9ca394464a").unwrap();
        assert!(id.starts_with_nibbles(&[0xc, 0xe, 0x0]));
        assert!(!id.starts_with_nibbles(&[0xc, 0xe, 0x1]));
        assert!(id.starts_with_nibbles(&[]));
        assert_eq!(hex_value(b'F'), Some(15));
        assert_eq!(hex_value(b'z'), None);
    }

    #[test]
    fn kinds_parse_and_print() {
        for kind in [ObjectKind::Commit, ObjectKind::Tree, ObjectKind::Blob, ObjectKind::Tag] {
            assert_eq!(ObjectKind::parse(kind.as_str().as_bytes()), Some(kind));
            assert_eq!(kind.to_string(), kind.as_str());
        }
        assert_eq!(ObjectKind::parse(b"blobs"), None);
        assert_eq!(ObjectId::hash_object(ObjectKind::Blob, b"x").short().len(), 7);
    }
}
