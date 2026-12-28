use std::fmt;

use sha2::{Digest, Sha256};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum FingerprintError {
    #[error("a fingerprint is 64 hexadecimal characters, found {0}")]
    Length(usize),
    #[error("a fingerprint holds only hexadecimal characters")]
    NotHex,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Fingerprint([u8; 32]);

impl Fingerprint {
    #[must_use]
    pub fn of(data: &[u8]) -> Self {
        let mut out = [0_u8; 32];
        out.copy_from_slice(&Sha256::digest(data));
        Self(out)
    }

    #[must_use]
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn from_hex(text: &str) -> Result<Self, FingerprintError> {
        let text = text.trim();
        if text.len() != 64 {
            return Err(FingerprintError::Length(text.len()));
        }
        let mut out = [0_u8; 32];
        for (index, byte) in out.iter_mut().enumerate() {
            let pair = text.get(index * 2..index * 2 + 2).ok_or(FingerprintError::NotHex)?;
            *byte = u8::from_str_radix(pair, 16).map_err(|_| FingerprintError::NotHex)?;
        }
        Ok(Self(out))
    }

    #[must_use]
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    #[must_use]
    pub fn to_hex(&self) -> String {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(64);
        for byte in self.0 {
            out.push(char::from(DIGITS[usize::from(byte >> 4)]));
            out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
        }
        out
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Fingerprint({})", self.to_hex())
    }
}
