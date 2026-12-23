use ed25519_compact::{PublicKey as Verifier, Signature};
use thiserror::Error;

use crate::hex;
use crate::key::{KeyId, PublicKey};

pub const SIGNATURE_BYTES: usize = 64;
pub const PROJECT_KEYS: &[&str] =
    &["ed25519:e7b29ec01bb40d7c575cd4f86d90eb08748e44b41063a4e84b558d02add5ebc7"];
const MAX_SIGNATURE_TEXT: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum VerifyError {
    #[error("no key is trusted, so no signature can be checked")]
    NoKeys,
    #[error("the signature file is not 128 hexadecimal digits")]
    Malformed,
    #[error("the signature does not match any of the {count} trusted keys")]
    Untrusted { count: usize },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keyring {
    keys: Vec<PublicKey>,
}

impl Keyring {
    pub fn new(keys: Vec<PublicKey>) -> Self {
        let mut unique: Vec<PublicKey> = Vec::with_capacity(keys.len());
        for key in keys {
            if !unique.contains(&key) {
                unique.push(key);
            }
        }
        Self { keys: unique }
    }

    pub fn project() -> Self {
        Self::new(PROJECT_KEYS.iter().filter_map(|text| PublicKey::parse(text).ok()).collect())
    }

    pub fn keys(&self) -> &[PublicKey] {
        &self.keys
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn verify(&self, message: &[u8], signature: &str) -> Result<KeyId, VerifyError> {
        if self.keys.is_empty() {
            return Err(VerifyError::NoKeys);
        }
        let signature = parse_signature(signature)?;
        self.keys
            .iter()
            .find(|key| Verifier::new(*key.as_bytes()).verify(message, &signature).is_ok())
            .map(PublicKey::id)
            .ok_or(VerifyError::Untrusted { count: self.keys.len() })
    }
}

fn parse_signature(text: &str) -> Result<Signature, VerifyError> {
    let text = text.trim();
    if text.len() > MAX_SIGNATURE_TEXT {
        return Err(VerifyError::Malformed);
    }
    let bytes = hex::decode(text).ok_or(VerifyError::Malformed)?;
    Signature::from_slice(&bytes).map_err(|_| VerifyError::Malformed)
}

#[cfg(test)]
mod tests {
    use super::{Keyring, VerifyError};
    use crate::PublicKey;

    const KEY: &str = "ed25519:d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
    const SIGNATURE: &str = "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b";
    const OTHER: &str = "ed25519:3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c";

    fn ring(keys: &[&str]) -> Keyring {
        Keyring::new(keys.iter().map(|key| PublicKey::parse(key).unwrap()).collect())
    }

    #[test]
    fn the_rfc_8032_vector_verifies() {
        let id = ring(&[OTHER, KEY]).verify(b"", SIGNATURE).unwrap();
        assert_eq!(id, PublicKey::parse(KEY).unwrap().id());
    }

    #[test]
    fn a_changed_message_a_wrong_key_or_a_flipped_bit_is_refused() {
        assert_eq!(ring(&[KEY]).verify(b"x", SIGNATURE), Err(VerifyError::Untrusted { count: 1 }));
        assert_eq!(ring(&[OTHER]).verify(b"", SIGNATURE), Err(VerifyError::Untrusted { count: 1 }));
        let mut flipped = SIGNATURE.to_owned();
        flipped.replace_range(0..1, "f");
        assert!(ring(&[KEY]).verify(b"", &flipped).is_err());
    }

    #[test]
    fn an_empty_keyring_and_a_malformed_signature_are_distinct_errors() {
        assert_eq!(Keyring::default().verify(b"", SIGNATURE), Err(VerifyError::NoKeys));
        for bad in ["", "abcd", &"0".repeat(129), &"g".repeat(128), &"a".repeat(1000)] {
            assert_eq!(ring(&[KEY]).verify(b"", bad), Err(VerifyError::Malformed), "{bad:.20}");
        }
    }

    #[test]
    fn duplicates_collapse_and_the_project_keyring_lists_the_published_keys() {
        assert_eq!(ring(&[KEY, KEY]).keys().len(), 1);
        let project = Keyring::project();
        assert!(!project.is_empty());
        assert_eq!(project.keys().len(), super::PROJECT_KEYS.len());
    }

    #[test]
    fn surrounding_whitespace_in_the_signature_file_is_ignored() {
        assert!(ring(&[KEY]).verify(b"", &format!("{SIGNATURE}\n")).is_ok());
    }
}
