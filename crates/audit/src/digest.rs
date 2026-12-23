use std::fmt;
use std::str::FromStr;

use serde::de::{self, Deserializer, Visitor};
use serde::{Deserialize, Serialize, Serializer};
use sha2::{Digest as _, Sha256};
use thiserror::Error;

pub const DIGEST_BYTES: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Digest([u8; DIGEST_BYTES]);

pub type Tag = Digest;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum DigestError {
    #[error("a digest is {expected} hexadecimal characters, found {0}", expected = DIGEST_BYTES * 2)]
    Length(usize),
    #[error("a digest holds only the characters 0-9 and a-f")]
    Character,
}

impl Digest {
    pub const ZERO: Self = Self([0; DIGEST_BYTES]);

    pub fn of(bytes: &[u8]) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        Self(hasher.finalize().into())
    }

    pub const fn from_bytes(bytes: [u8; DIGEST_BYTES]) -> Self {
        Self(bytes)
    }

    pub const fn as_bytes(&self) -> &[u8; DIGEST_BYTES] {
        &self.0
    }

    pub fn is_zero(&self) -> bool {
        self.0 == [0; DIGEST_BYTES]
    }

    pub fn to_hex(&self) -> String {
        hex_of(&self.0)
    }

    pub fn short(&self) -> String {
        self.to_hex().chars().take(12).collect()
    }
}

pub(crate) fn hex_of(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(char::from(DIGITS[usize::from(byte >> 4)]));
        text.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    text
}

pub(crate) fn nibble(character: u8) -> Option<u8> {
    match character {
        b'0'..=b'9' => Some(character - b'0'),
        b'a'..=b'f' => Some(character - b'a' + 10),
        _ => None,
    }
}

pub(crate) fn bytes_of_hex<const N: usize>(text: &str) -> Result<[u8; N], DigestError> {
    let raw = text.as_bytes();
    if raw.len() != N * 2 {
        return Err(DigestError::Length(raw.len()));
    }
    let mut bytes = [0_u8; N];
    let (pairs, _) = raw.as_chunks::<2>();
    for (slot, [high, low]) in bytes.iter_mut().zip(pairs) {
        let (Some(high), Some(low)) = (nibble(*high), nibble(*low)) else {
            return Err(DigestError::Character);
        };
        *slot = (high << 4) | low;
    }
    Ok(bytes)
}

impl FromStr for Digest {
    type Err = DigestError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        bytes_of_hex::<DIGEST_BYTES>(text).map(Self)
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.to_hex())
    }
}

impl fmt::Debug for Digest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Digest({})", self.to_hex())
    }
}

impl Serialize for Digest {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

struct DigestVisitor;

impl Visitor<'_> for DigestVisitor {
    type Value = Digest;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} lowercase hexadecimal characters", DIGEST_BYTES * 2)
    }

    fn visit_str<E: de::Error>(self, text: &str) -> Result<Digest, E> {
        text.parse().map_err(E::custom)
    }
}

impl<'de> Deserialize<'de> for Digest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(DigestVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::{Digest, DigestError};

    #[test]
    fn the_digest_of_nothing_is_the_well_known_value() {
        assert_eq!(
            Digest::of(b"").to_hex(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn hexadecimal_text_round_trips() {
        let digest = Digest::of(b"audit");
        assert_eq!(digest.to_hex().parse::<Digest>().unwrap(), digest);
        assert_eq!(digest.to_string(), digest.to_hex());
        assert_eq!(digest.short().len(), 12);
    }

    #[test]
    fn wrong_length_and_wrong_characters_are_refused() {
        assert_eq!("ab".parse::<Digest>(), Err(DigestError::Length(2)));
        let upper = "E".repeat(64);
        assert_eq!(upper.parse::<Digest>(), Err(DigestError::Character));
        let wrong = "g".repeat(64);
        assert_eq!(wrong.parse::<Digest>(), Err(DigestError::Character));
    }

    #[test]
    fn serde_uses_the_hexadecimal_text() {
        let digest = Digest::of(b"x");
        let json = serde_json::to_string(&digest).unwrap();
        assert_eq!(json, format!("\"{}\"", digest.to_hex()));
        assert_eq!(serde_json::from_str::<Digest>(&json).unwrap(), digest);
        assert!(serde_json::from_str::<Digest>("\"zz\"").is_err());
        let value = serde_json::to_value(digest).unwrap();
        assert_eq!(serde_json::from_value::<Digest>(value).unwrap(), digest);
        assert!(serde_json::from_value::<Digest>(serde_json::json!(5)).is_err());
    }

    #[test]
    fn zero_is_recognised() {
        assert!(Digest::ZERO.is_zero());
        assert!(!Digest::of(b"x").is_zero());
    }
}
