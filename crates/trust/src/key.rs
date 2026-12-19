use std::fmt;

use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::hex;

pub const KEY_PREFIX: &str = "ed25519:";
const KEY_BYTES: usize = 32;
const ID_BYTES: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum KeyError {
    #[error("a trusted key is written as `ed25519:` followed by 64 hexadecimal digits")]
    Format,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KeyId([u8; ID_BYTES]);

impl fmt::Display for KeyId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&hex::encode(&self.0))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PublicKey([u8; KEY_BYTES]);

impl PublicKey {
    pub fn from_bytes(bytes: [u8; KEY_BYTES]) -> Self {
        Self(bytes)
    }

    pub fn parse(text: &str) -> Result<Self, KeyError> {
        let digits = text.trim().strip_prefix(KEY_PREFIX).ok_or(KeyError::Format)?;
        let bytes = hex::decode(digits).ok_or(KeyError::Format)?;
        let array: [u8; KEY_BYTES] = bytes.try_into().map_err(|_| KeyError::Format)?;
        Ok(Self(array))
    }

    pub fn as_bytes(&self) -> &[u8; KEY_BYTES] {
        &self.0
    }

    pub fn id(&self) -> KeyId {
        let digest = Sha256::digest(self.0);
        let mut id = [0_u8; ID_BYTES];
        id.copy_from_slice(&digest[..ID_BYTES]);
        KeyId(id)
    }
}

impl fmt::Display for PublicKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{KEY_PREFIX}{}", hex::encode(&self.0))
    }
}

#[cfg(test)]
mod tests {
    use super::{KeyError, PublicKey};

    const KEY: &str = "ed25519:d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";

    #[test]
    fn a_key_round_trips_and_has_a_stable_short_id() {
        let key = PublicKey::parse(KEY).unwrap();
        assert_eq!(key.to_string(), KEY);
        assert_eq!(key.id().to_string().len(), 16);
        assert_eq!(key.id(), PublicKey::parse(&format!(" {KEY}\n")).unwrap().id());
    }

    #[test]
    fn malformed_keys_are_refused() {
        for bad in [
            "",
            "d75a",
            "ed25519:",
            "ed25519:zz",
            "rsa:d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
            "ed25519:d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a00",
        ] {
            assert_eq!(PublicKey::parse(bad), Err(KeyError::Format), "{bad:?}");
        }
    }
}
