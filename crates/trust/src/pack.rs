use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use crate::KeyId;
use crate::keyring::{Keyring, VerifyError};

pub const MANIFEST_FILE: &str = "manifest.toml";
pub const SIGNATURE_FILE: &str = "manifest.toml.sig";
pub const MAX_MANIFEST_BYTES: u64 = 1 << 20;
pub const MAX_SIGNATURE_FILE_BYTES: u64 = 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackSignature {
    Unsigned,
    Unchecked,
    Valid(KeyId),
    Invalid(VerifyError),
    Unreadable(String),
}

impl PackSignature {
    pub fn is_acceptable(&self, required: bool) -> bool {
        match self {
            Self::Valid(_) => true,
            Self::Unsigned | Self::Unchecked => !required,
            Self::Invalid(_) | Self::Unreadable(_) => false,
        }
    }
}

fn read_bounded(path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > limit {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "the file is larger than allowed"));
    }
    Ok(Some(bytes))
}

pub fn check_pack(dir: &Path, keyring: &Keyring) -> PackSignature {
    let signature = match read_bounded(&dir.join(SIGNATURE_FILE), MAX_SIGNATURE_FILE_BYTES) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return PackSignature::Unsigned,
        Err(error) => return PackSignature::Unreadable(format!("{SIGNATURE_FILE}: {error}")),
    };
    if keyring.is_empty() {
        return PackSignature::Unchecked;
    }
    let manifest = match read_bounded(&dir.join(MANIFEST_FILE), MAX_MANIFEST_BYTES) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return PackSignature::Unreadable(format!("{MANIFEST_FILE} is missing")),
        Err(error) => return PackSignature::Unreadable(format!("{MANIFEST_FILE}: {error}")),
    };
    let Ok(signature) = String::from_utf8(signature) else {
        return PackSignature::Invalid(VerifyError::Malformed);
    };
    match keyring.verify(&manifest, &signature) {
        Ok(id) => PackSignature::Valid(id),
        Err(error) => PackSignature::Invalid(error),
    }
}

#[cfg(all(test, feature = "sign"))]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::fs;

    use super::{PackSignature, check_pack};
    use crate::{Keyring, SigningKey, VerifyError};

    fn pack(manifest: &[u8], signature: Option<&str>) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("manifest.toml"), manifest).unwrap();
        if let Some(signature) = signature {
            fs::write(dir.path().join("manifest.toml.sig"), signature).unwrap();
        }
        dir
    }

    fn key() -> SigningKey {
        SigningKey::from_seed([1; 32])
    }

    fn ring() -> Keyring {
        Keyring::new(vec![key().public()])
    }

    #[test]
    fn a_signed_pack_verifies_and_names_the_key() {
        let dir = pack(b"schema = 1\n", Some(&key().sign(b"schema = 1\n")));
        assert_eq!(check_pack(dir.path(), &ring()), PackSignature::Valid(key().public().id()));
    }

    #[test]
    fn a_tampered_manifest_or_a_foreign_key_is_invalid() {
        let dir = pack(b"schema = 1\nname = \"x\"\n", Some(&key().sign(b"schema = 1\n")));
        assert!(matches!(
            check_pack(dir.path(), &ring()),
            PackSignature::Invalid(VerifyError::Untrusted { .. })
        ));
        let foreign = Keyring::new(vec![SigningKey::from_seed([2; 32]).public()]);
        let dir = pack(b"a", Some(&key().sign(b"a")));
        assert!(matches!(check_pack(dir.path(), &foreign), PackSignature::Invalid(_)));
    }

    #[test]
    fn missing_signature_and_empty_keyring_are_distinct() {
        let dir = pack(b"a", None);
        assert_eq!(check_pack(dir.path(), &ring()), PackSignature::Unsigned);
        let dir = pack(b"a", Some(&key().sign(b"a")));
        assert_eq!(check_pack(dir.path(), &Keyring::default()), PackSignature::Unchecked);
    }

    #[test]
    fn requirement_decides_whether_unsigned_is_acceptable() {
        assert!(PackSignature::Unsigned.is_acceptable(false));
        assert!(!PackSignature::Unsigned.is_acceptable(true));
        assert!(!PackSignature::Unchecked.is_acceptable(true));
        assert!(!PackSignature::Invalid(VerifyError::Malformed).is_acceptable(false));
        assert!(PackSignature::Valid(key().public().id()).is_acceptable(true));
    }

    #[test]
    fn oversized_and_garbage_signature_files_are_refused() {
        let dir = pack(b"a", Some(&"0".repeat(5000)));
        assert!(matches!(check_pack(dir.path(), &ring()), PackSignature::Unreadable(_)));
        let dir = pack(b"a", Some("not hex"));
        assert_eq!(check_pack(dir.path(), &ring()), PackSignature::Invalid(VerifyError::Malformed));
    }
}
