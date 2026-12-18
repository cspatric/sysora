use std::fs::{self, DirBuilder, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::error::SecretError;
use crate::reference::{SecretRef, valid_credential_name};
use crate::resolver::check_directory;
use crate::secret::Secret;

const FILE_MODE: u32 = 0o600;
const DIRECTORY_MODE: u32 = 0o700;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretStore {
    directory: PathBuf,
    owner: u32,
}

impl SecretStore {
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self::owned_by(directory, rustix::process::geteuid().as_raw())
    }

    pub fn owned_by(directory: impl Into<PathBuf>, owner: u32) -> Self {
        Self { directory: directory.into(), owner }
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn path_of(&self, name: &str) -> Result<PathBuf, SecretError> {
        if !valid_credential_name(name) {
            return Err(SecretError::InvalidName { name: name.to_owned() });
        }
        Ok(self.directory.join(name))
    }

    pub fn put(&self, name: &str, secret: &Secret) -> Result<SecretRef, SecretError> {
        let target = self.path_of(name)?;
        let failed = |path: &Path| {
            let path = path.to_path_buf();
            move |source| SecretError::Write { path, source }
        };
        if self.directory.exists() {
            check_directory(&self.directory, self.owner)?;
        } else {
            DirBuilder::new()
                .recursive(true)
                .mode(DIRECTORY_MODE)
                .create(&self.directory)
                .map_err(failed(&self.directory))?;
            fs::set_permissions(&self.directory, fs::Permissions::from_mode(DIRECTORY_MODE))
                .map_err(failed(&self.directory))?;
        }
        let staging = self.directory.join(format!(".{name}.new-{}", std::process::id()));
        let _ = fs::remove_file(&staging);
        let written = (|| {
            let mut file =
                OpenOptions::new().write(true).create_new(true).mode(FILE_MODE).open(&staging)?;
            file.write_all(secret.expose_bytes())?;
            file.sync_all()?;
            fs::rename(&staging, &target)
        })();
        if let Err(source) = written {
            let _ = fs::remove_file(&staging);
            return Err(SecretError::Write { path: target, source });
        }
        SecretRef::file(target).map_err(|_| SecretError::InvalidName { name: name.to_owned() })
    }

    pub fn remove(&self, name: &str) -> Result<bool, SecretError> {
        let target = self.path_of(name)?;
        match fs::remove_file(&target) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(source) => Err(SecretError::Write { path: target, source }),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use super::SecretStore;
    use crate::{Resolver, Secret, SecretError};

    fn store_in(root: &std::path::Path) -> SecretStore {
        SecretStore::new(root.join("secrets"))
    }

    #[test]
    fn a_stored_secret_is_private_and_resolves_back() {
        let root = tempfile::tempdir().unwrap();
        let store = store_in(root.path());
        let reference = store.put("anthropic", &Secret::from_text("sk-store-0123456789")).unwrap();
        let path = store.path_of("anthropic").unwrap();
        assert_eq!(reference.to_string(), format!("file:{}", path.display()));
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::metadata(store.directory()).unwrap().permissions().mode() & 0o777, 0o700);
        let resolved = Resolver::from_process().resolve(&reference).unwrap();
        assert_eq!(resolved.expose_text(), Some("sk-store-0123456789"));
    }

    #[test]
    fn storing_again_replaces_the_value_and_leaves_nothing_behind() {
        let root = tempfile::tempdir().unwrap();
        let store = store_in(root.path());
        store.put("key", &Secret::from_text("first-value-aaaa")).unwrap();
        let reference = store.put("key", &Secret::from_text("second-value-bbbb")).unwrap();
        let resolved = Resolver::from_process().resolve(&reference).unwrap();
        assert_eq!(resolved.expose_text(), Some("second-value-bbbb"));
        let names: Vec<String> = fs::read_dir(store.directory())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["key"]);
    }

    #[test]
    fn a_name_cannot_leave_the_directory() {
        let root = tempfile::tempdir().unwrap();
        let store = store_in(root.path());
        for name in ["", "../x", "a/b", ".hidden", "a b", "x\0y"] {
            let error = store.put(name, &Secret::from_text("value-0123456789")).unwrap_err();
            assert!(matches!(error, SecretError::InvalidName { .. }), "{name:?}");
        }
        assert!(!store.directory().exists());
    }

    #[test]
    fn an_open_directory_is_not_trusted() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("secrets");
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();
        let error = SecretStore::new(&directory)
            .put("key", &Secret::from_text("value-0123456789"))
            .unwrap_err();
        assert!(matches!(error, SecretError::TooPermissive { .. }), "{error}");
        assert!(!directory.join("key").exists());
    }

    #[test]
    fn removing_reports_whether_anything_was_there() {
        let root = tempfile::tempdir().unwrap();
        let store = store_in(root.path());
        store.put("key", &Secret::from_text("value-0123456789")).unwrap();
        assert!(store.remove("key").unwrap());
        assert!(!store.remove("key").unwrap());
    }
}
