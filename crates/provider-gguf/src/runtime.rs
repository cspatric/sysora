use std::fmt::Write as _;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use sysora_provider::{ErrorKind, ProviderError};
use sysora_secret::Secret;

pub const KEY_BYTES: usize = 32;

fn unavailable(message: &str) -> ProviderError {
    ProviderError::new(ErrorKind::Unavailable, message)
}

fn random(bytes: usize) -> Result<Vec<u8>, ProviderError> {
    let mut buffer = vec![0_u8; bytes];
    File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(&mut buffer))
        .map_err(|_| unavailable("no random bytes are available to make a key"))?;
    Ok(buffer)
}

pub fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

pub fn new_key() -> Result<Secret, ProviderError> {
    Ok(Secret::from_text(&hex(&random(KEY_BYTES)?)))
}

#[derive(Debug)]
pub struct RuntimeDir {
    path: PathBuf,
}

impl RuntimeDir {
    pub fn create(base: &Path) -> Result<Self, ProviderError> {
        let name = format!("sysora-gguf-{}-{}", std::process::id(), hex(&random(6)?));
        let path = base.join(name);
        DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|_| unavailable("the private runtime directory could not be created"))?;
        Ok(Self { path })
    }

    #[cfg(test)]
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn key_file(&self) -> PathBuf {
        self.path.join("api-key")
    }

    pub fn write_key(&self, key: &Secret) -> Result<PathBuf, ProviderError> {
        let path = self.key_file();
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|_| unavailable("the key file could not be created"))?;
        file.write_all(key.expose_bytes())
            .and_then(|()| file.flush())
            .map_err(|_| unavailable("the key file could not be written"))?;
        Ok(path)
    }
}

impl Drop for RuntimeDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::{RuntimeDir, hex, new_key};

    #[test]
    fn keys_are_random_hex_of_the_documented_length() {
        let first = new_key().unwrap();
        let second = new_key().unwrap();
        let text = first.expose_text().unwrap();
        assert_eq!(text.len(), 64);
        assert!(text.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert!(!first.matches(second.expose_bytes()));
        assert_eq!(hex(&[0, 15, 255]), "000fff");
    }

    #[test]
    fn the_directory_and_the_key_file_are_private_and_vanish_with_the_owner() {
        let base = tempfile::tempdir().unwrap();
        let path;
        {
            let runtime = RuntimeDir::create(base.path()).unwrap();
            path = runtime.path().to_path_buf();
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode & 0o077, 0, "{mode:o}");
            let key = new_key().unwrap();
            let file = runtime.write_key(&key).unwrap();
            let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
            assert_eq!(std::fs::read(&file).unwrap(), key.expose_bytes());
            assert!(runtime.write_key(&key).is_err(), "an existing key file is never overwritten");
            assert!(path.file_name().unwrap().to_string_lossy().starts_with("sysora-gguf-"));
        }
        assert!(!path.exists());
    }

    #[test]
    fn two_directories_never_share_a_name() {
        let base = tempfile::tempdir().unwrap();
        let first = RuntimeDir::create(base.path()).unwrap();
        let second = RuntimeDir::create(base.path()).unwrap();
        assert_ne!(first.path(), second.path());
        assert!(RuntimeDir::create(&base.path().join("absent")).is_err());
    }
}
