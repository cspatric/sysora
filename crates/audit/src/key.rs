use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use hmac::{Hmac, KeyInit, Mac};
use rustix::fs::OFlags;
use rustix::io::Errno;
use rustix::process::geteuid;
use rustix::rand::{GetRandomFlags, getrandom};
use sha2::Sha256;
use thiserror::Error;
use zeroize::Zeroizing;

use crate::digest::{DigestError, Tag, bytes_of_hex, hex_of};

pub const KEY_BYTES: usize = 32;

const SIGN_DOMAIN: u8 = 0x01;
const EVOLVE_DOMAIN: u8 = 0x02;
const MAX_KEY_FILE_BYTES: u64 = 256;
const GROUP_AND_OTHERS: u32 = 0o077;
const CREDENTIALS_DIRECTORY: &str = "CREDENTIALS_DIRECTORY";

type Hmac256 = Hmac<Sha256>;

#[derive(Debug, Error)]
pub enum KeyError {
    #[error("a key is {expected} lowercase hexadecimal characters", expected = KEY_BYTES * 2)]
    Format,
    #[error("cannot read the random source")]
    Random(#[source] io::Error),
    #[error("cannot read the key file {}", .path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("the key file {} is a link or is not a regular file", .0.display())]
    NotRegular(PathBuf),
    #[error(
        "the key file {} must not be accessible to group or others, its mode is {mode:03o}",
        .path.display()
    )]
    Permissions { path: PathBuf, mode: u32 },
    #[error(
        "the key file {} belongs to user {owner}, who is neither the current user nor root",
        .path.display()
    )]
    Owner { path: PathBuf, owner: u32 },
    #[error("the file {} is larger than the limit", .0.display())]
    TooLarge(PathBuf),
    #[error("`{0}` is not a key reference, use file:/absolute/path or credential:name")]
    Reference(String),
    #[error("CREDENTIALS_DIRECTORY is not set, a credential reference works only under systemd")]
    NoCredentialsDirectory,
    #[error("`{0}` is not a valid credential name")]
    CredentialName(String),
    #[error("the keyed hash cannot be computed")]
    Derive,
}

impl From<DigestError> for KeyError {
    fn from(_: DigestError) -> Self {
        Self::Format
    }
}

#[derive(Clone)]
pub struct Key(Zeroizing<[u8; KEY_BYTES]>);

impl fmt::Debug for Key {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Key(<redacted>)")
    }
}

impl PartialEq for Key {
    fn eq(&self, other: &Self) -> bool {
        let difference = self.0.iter().zip(other.0.iter()).fold(0_u8, |all, (a, b)| all | (a ^ b));
        difference == 0
    }
}

impl Eq for Key {}

impl Key {
    pub fn generate() -> Result<Self, KeyError> {
        let mut bytes = Zeroizing::new([0_u8; KEY_BYTES]);
        fill_random(&mut bytes[..])?;
        Ok(Self(bytes))
    }

    pub fn from_hex(text: &str) -> Result<Self, KeyError> {
        let lowered = Zeroizing::new(text.trim().to_ascii_lowercase());
        let bytes = bytes_of_hex::<KEY_BYTES>(&lowered)?;
        Ok(Self(Zeroizing::new(bytes)))
    }

    pub fn to_hex(&self) -> Zeroizing<String> {
        Zeroizing::new(hex_of(&self.0[..]))
    }

    pub fn evolve(&self) -> Result<Self, KeyError> {
        let mut mac = self.mac()?;
        mac.update(&[EVOLVE_DOMAIN]);
        Ok(Self(Zeroizing::new(mac.finalize().into_bytes().into())))
    }

    pub fn advance(&self, steps: u64) -> Result<Self, KeyError> {
        let mut key = self.clone();
        for _ in 0..steps {
            key = key.evolve()?;
        }
        Ok(key)
    }

    pub(crate) fn sign(&self, chain: &str, entry: &[u8]) -> Result<Tag, KeyError> {
        let mut mac = self.mac()?;
        feed(&mut mac, chain, entry);
        Ok(Tag::from_bytes(mac.finalize().into_bytes().into()))
    }

    pub(crate) fn accepts(&self, chain: &str, entry: &[u8], tag: &Tag) -> Result<bool, KeyError> {
        let mut mac = self.mac()?;
        feed(&mut mac, chain, entry);
        Ok(mac.verify_slice(tag.as_bytes()).is_ok())
    }

    fn mac(&self) -> Result<Hmac256, KeyError> {
        Hmac256::new_from_slice(&self.0[..]).map_err(|_| KeyError::Derive)
    }
}

pub(crate) fn fill_random(buffer: &mut [u8]) -> Result<(), KeyError> {
    let mut filled = 0;
    while filled < buffer.len() {
        let written = getrandom(&mut buffer[filled..], GetRandomFlags::empty())
            .map_err(|errno| KeyError::Random(errno.into()))?;
        if written == 0 {
            return Err(KeyError::Random(io::ErrorKind::UnexpectedEof.into()));
        }
        filled += written;
    }
    Ok(())
}

pub(crate) fn random_hex(bytes: usize) -> Result<String, KeyError> {
    let mut buffer = vec![0_u8; bytes];
    fill_random(&mut buffer)?;
    Ok(hex_of(&buffer))
}

fn feed(mac: &mut Hmac256, chain: &str, entry: &[u8]) {
    let length = u32::try_from(chain.len()).unwrap_or(u32::MAX);
    mac.update(&[SIGN_DOMAIN]);
    mac.update(&length.to_be_bytes());
    mac.update(chain.as_bytes());
    mac.update(entry);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyRef {
    File(PathBuf),
    Credential(String),
}

impl FromStr for KeyRef {
    type Err = KeyError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if let Some(path) = text.strip_prefix("file:") {
            let path = Path::new(path);
            if !path.is_absolute() {
                return Err(KeyError::Reference(text.to_owned()));
            }
            return Ok(Self::File(path.to_path_buf()));
        }
        if let Some(name) = text.strip_prefix("credential:") {
            if !valid_credential_name(name) {
                return Err(KeyError::CredentialName(name.to_owned()));
            }
            return Ok(Self::Credential(name.to_owned()));
        }
        Err(KeyError::Reference(text.to_owned()))
    }
}

impl fmt::Display for KeyRef {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File(path) => write!(formatter, "file:{}", path.display()),
            Self::Credential(name) => write!(formatter, "credential:{name}"),
        }
    }
}

fn valid_credential_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

impl KeyRef {
    pub fn load(&self) -> Result<Key, KeyError> {
        let directory = std::env::var_os(CREDENTIALS_DIRECTORY).map(PathBuf::from);
        self.load_with(directory.as_deref())
    }

    pub fn load_with(&self, credentials: Option<&Path>) -> Result<Key, KeyError> {
        match self {
            Self::File(path) => read_key_file(path),
            Self::Credential(name) => {
                let directory = credentials.ok_or(KeyError::NoCredentialsDirectory)?;
                read_key_file(&directory.join(name))
            }
        }
    }
}

pub(crate) fn is_trusted_owner(owner: u32, current: u32) -> bool {
    owner == current || owner == 0
}

pub(crate) fn open_private_file(path: &Path, max_bytes: u64) -> Result<File, KeyError> {
    let read = |source: io::Error| KeyError::Read { path: path.to_path_buf(), source };
    let nofollow = i32::try_from(OFlags::NOFOLLOW.bits()).unwrap_or(0);
    let file = match OpenOptions::new().read(true).custom_flags(nofollow).open(path) {
        Ok(file) => file,
        Err(source) if source.raw_os_error() == Some(Errno::LOOP.raw_os_error()) => {
            return Err(KeyError::NotRegular(path.to_path_buf()));
        }
        Err(source) => return Err(read(source)),
    };
    let metadata = file.metadata().map_err(read)?;
    if !metadata.file_type().is_file() {
        return Err(KeyError::NotRegular(path.to_path_buf()));
    }
    if metadata.mode() & GROUP_AND_OTHERS != 0 {
        return Err(KeyError::Permissions {
            path: path.to_path_buf(),
            mode: metadata.mode() & 0o777,
        });
    }
    if !is_trusted_owner(metadata.uid(), geteuid().as_raw()) {
        return Err(KeyError::Owner { path: path.to_path_buf(), owner: metadata.uid() });
    }
    if metadata.len() > max_bytes {
        return Err(KeyError::TooLarge(path.to_path_buf()));
    }
    Ok(file)
}

fn read_key_file(path: &Path) -> Result<Key, KeyError> {
    let file = open_private_file(path, MAX_KEY_FILE_BYTES)?;
    let mut text = Zeroizing::new(String::new());
    file.take(MAX_KEY_FILE_BYTES)
        .read_to_string(&mut text)
        .map_err(|source| KeyError::Read { path: path.to_path_buf(), source })?;
    Key::from_hex(&text)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::{Key, KeyError, KeyRef};
    use crate::digest::Digest;

    fn key_file(directory: &std::path::Path, mode: u32) -> std::path::PathBuf {
        let path = directory.join("audit.key");
        fs::write(&path, format!("{}\n", Key::generate().unwrap().to_hex().as_str())).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        path
    }

    #[test]
    fn generated_keys_differ_and_never_print() {
        let first = Key::generate().unwrap();
        let second = Key::generate().unwrap();
        assert_ne!(first, second);
        assert_eq!(format!("{first:?}"), "Key(<redacted>)");
        assert!(!format!("{first:?}").contains(first.to_hex().as_str()));
    }

    #[test]
    fn hexadecimal_text_round_trips_and_uppercase_is_accepted() {
        let key = Key::generate().unwrap();
        let hex = key.to_hex();
        assert_eq!(Key::from_hex(&hex).unwrap(), key);
        assert_eq!(Key::from_hex(&hex.to_uppercase()).unwrap(), key);
        assert!(matches!(Key::from_hex("abc"), Err(KeyError::Format)));
        assert!(matches!(Key::from_hex(&"zz".repeat(32)), Err(KeyError::Format)));
    }

    #[test]
    fn evolution_is_deterministic_and_moves_the_key() {
        let key = Key::from_hex(&"11".repeat(32)).unwrap();
        let next = key.evolve().unwrap();
        assert_ne!(next, key);
        assert_eq!(next, key.evolve().unwrap());
        assert_eq!(
            key.advance(3).unwrap(),
            key.evolve().unwrap().evolve().unwrap().evolve().unwrap()
        );
        assert_eq!(key.advance(0).unwrap(), key);
    }

    #[test]
    fn a_tag_binds_the_chain_the_key_and_every_byte() {
        let key = Key::from_hex(&"22".repeat(32)).unwrap();
        let tag = key.sign("chain-a", b"entry").unwrap();
        assert!(key.accepts("chain-a", b"entry", &tag).unwrap());
        assert!(!key.accepts("chain-b", b"entry", &tag).unwrap());
        assert!(!key.accepts("chain-a", b"entrx", &tag).unwrap());
        assert!(!key.evolve().unwrap().accepts("chain-a", b"entry", &tag).unwrap());
        assert!(!key.accepts("chain-a", b"entry", &Digest::ZERO).unwrap());
    }

    #[test]
    fn the_hmac_primitive_matches_the_published_test_vector() {
        use hmac::{KeyInit, Mac};

        let mut mac = super::Hmac256::new_from_slice(&[0x0b; 20]).unwrap();
        mac.update(b"Hi There");
        let tag: [u8; 32] = mac.finalize().into_bytes().into();
        assert_eq!(
            crate::digest::hex_of(&tag),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
    }

    #[test]
    fn a_tag_is_the_hmac_of_the_domain_the_chain_length_the_chain_and_the_entry() {
        use hmac::{KeyInit, Mac};

        let key = Key::from_hex(&"0b".repeat(32)).unwrap();
        let mut mac = super::Hmac256::new_from_slice(&[0x0b; 32]).unwrap();
        mac.update(&[1]);
        mac.update(&7_u32.to_be_bytes());
        mac.update(b"chain-1");
        mac.update(b"entry");
        let expected: [u8; 32] = mac.finalize().into_bytes().into();
        assert_eq!(key.sign("chain-1", b"entry").unwrap().as_bytes(), &expected);
    }

    #[test]
    fn the_next_key_is_the_hmac_of_the_evolution_domain() {
        use hmac::{KeyInit, Mac};

        let key = Key::from_hex(&"5a".repeat(32)).unwrap();
        let mut mac = super::Hmac256::new_from_slice(&[0x5a; 32]).unwrap();
        mac.update(&[2]);
        let expected: [u8; 32] = mac.finalize().into_bytes().into();
        assert_eq!(key.evolve().unwrap().to_hex().as_str(), crate::digest::hex_of(&expected));
    }

    #[test]
    fn references_parse_and_print() {
        let file: KeyRef = "file:/etc/sysora/audit.key".parse().unwrap();
        assert_eq!(file, KeyRef::File("/etc/sysora/audit.key".into()));
        assert_eq!(file.to_string(), "file:/etc/sysora/audit.key");
        let credential: KeyRef = "credential:audit-key".parse().unwrap();
        assert_eq!(credential.to_string(), "credential:audit-key");
        for bad in ["audit.key", "file:relative", "env:KEY", "credential:", "credential:../x", ""] {
            assert!(bad.parse::<KeyRef>().is_err(), "{bad}");
        }
    }

    #[test]
    fn a_private_regular_file_loads() {
        let directory = tempfile::tempdir().unwrap();
        let path = key_file(directory.path(), 0o600);
        assert!(KeyRef::File(path).load().is_ok());
    }

    #[test]
    fn a_file_that_others_can_read_is_refused_and_the_key_is_not_in_the_error() {
        let directory = tempfile::tempdir().unwrap();
        let path = key_file(directory.path(), 0o640);
        let secret = fs::read_to_string(&path).unwrap();
        let error = KeyRef::File(path).load().unwrap_err();
        assert!(matches!(error, KeyError::Permissions { mode: 0o640, .. }));
        assert!(!error.to_string().contains(secret.trim()));
    }

    #[test]
    fn a_symbolic_link_and_a_directory_are_refused() {
        let directory = tempfile::tempdir().unwrap();
        let path = key_file(directory.path(), 0o600);
        let link = directory.path().join("link.key");
        symlink(&path, &link).unwrap();
        assert!(matches!(KeyRef::File(link).load(), Err(KeyError::NotRegular(_))));
        assert!(matches!(
            KeyRef::File(directory.path().to_path_buf()).load(),
            Err(KeyError::NotRegular(_))
        ));
    }

    #[test]
    fn a_missing_oversized_or_malformed_file_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("nothing");
        assert!(matches!(KeyRef::File(missing).load(), Err(KeyError::Read { .. })));
        let path = directory.path().join("big.key");
        fs::write(&path, "a".repeat(1_000)).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(matches!(KeyRef::File(path.clone()).load(), Err(KeyError::TooLarge(_))));
        fs::write(&path, "not a key").unwrap();
        assert!(matches!(KeyRef::File(path).load(), Err(KeyError::Format)));
    }

    #[test]
    fn only_the_current_user_and_root_own_trusted_files() {
        assert!(super::is_trusted_owner(1000, 1000));
        assert!(super::is_trusted_owner(0, 1000));
        assert!(!super::is_trusted_owner(1001, 1000));
        assert!(super::is_trusted_owner(0, 0));
    }

    #[test]
    fn a_credential_is_read_below_the_credentials_directory() {
        let directory = tempfile::tempdir().unwrap();
        let path = key_file(directory.path(), 0o400);
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        let reference = KeyRef::Credential(name);
        assert!(reference.load_with(Some(directory.path())).is_ok());
        assert!(matches!(reference.load_with(None), Err(KeyError::NoCredentialsDirectory)));
    }
}
