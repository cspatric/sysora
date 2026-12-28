use std::ffi::OsString;
use std::fmt;
use std::fs::File;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::error::SecretError;
use crate::reference::SecretRef;
use crate::secret::{MAX_SECRET_BYTES, Secret, ValueProblem};

const CREDENTIALS_VARIABLE: &str = "CREDENTIALS_DIRECTORY";
const GROUP_AND_WORLD: u32 = 0o077;

type Lookup = dyn Fn(&str) -> Option<OsString> + Send + Sync;

#[derive(Clone)]
pub struct Resolver {
    lookup: Arc<Lookup>,
    euid: u32,
}

impl Resolver {
    pub fn from_process() -> Self {
        Self::new(|name| std::env::var_os(name), rustix::process::geteuid().as_raw())
    }

    pub fn new(
        lookup: impl Fn(&str) -> Option<OsString> + Send + Sync + 'static,
        euid: u32,
    ) -> Self {
        Self { lookup: Arc::new(lookup), euid }
    }

    pub fn euid(&self) -> u32 {
        self.euid
    }

    pub fn resolve(&self, reference: &SecretRef) -> Result<Secret, SecretError> {
        match reference {
            SecretRef::Environment(name) => self.read_environment(reference, name),
            SecretRef::File(path) => self.read_file(reference, path),
            SecretRef::Credential(name) => {
                let directory = self.credentials_directory()?;
                self.read_file(reference, &directory.join(name))
            }
        }
    }

    pub fn credentials_directory(&self) -> Result<PathBuf, SecretError> {
        let directory = (self.lookup)(CREDENTIALS_VARIABLE)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or(SecretError::NoCredentialsDirectory)?;
        check_directory(&directory, self.euid)?;
        Ok(directory)
    }

    fn read_environment(&self, reference: &SecretRef, name: &str) -> Result<Secret, SecretError> {
        let value = (self.lookup)(name)
            .ok_or_else(|| SecretError::MissingEnvironment { name: name.to_owned() })?;
        accept(Secret::new(value.as_bytes().to_vec()), reference)
    }

    fn read_file(&self, reference: &SecretRef, path: &Path) -> Result<Secret, SecretError> {
        let file = File::open(path)
            .map_err(|source| SecretError::Open { path: path.to_path_buf(), source })?;
        let metadata = file
            .metadata()
            .map_err(|source| SecretError::Open { path: path.to_path_buf(), source })?;
        if !metadata.is_file() {
            return Err(SecretError::NotAFile { path: path.to_path_buf() });
        }
        if metadata.mode() & GROUP_AND_WORLD != 0 {
            return Err(SecretError::TooPermissive {
                path: path.to_path_buf(),
                mode: metadata.mode() & 0o7777,
            });
        }
        if metadata.uid() != self.euid {
            return Err(SecretError::WrongOwner {
                path: path.to_path_buf(),
                owner: metadata.uid(),
                expected: self.euid,
            });
        }
        if !usize::try_from(metadata.len()).is_ok_and(|length| length <= MAX_SECRET_BYTES) {
            return Err(SecretError::TooLarge {
                path: path.to_path_buf(),
                limit: MAX_SECRET_BYTES,
            });
        }
        let mut secret =
            Secret::read_from(file, MAX_SECRET_BYTES).map_err(|error| match error {
                SecretError::TooLongValue { limit } => {
                    SecretError::TooLarge { path: path.to_path_buf(), limit }
                }
                other => other,
            })?;
        secret.trim_final_newline();
        accept(secret, reference)
    }
}

impl fmt::Debug for Resolver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Resolver").field("euid", &self.euid).finish_non_exhaustive()
    }
}

pub(crate) fn check_directory(path: &Path, euid: u32) -> Result<(), SecretError> {
    let metadata = std::fs::metadata(path)
        .map_err(|source| SecretError::Open { path: path.to_path_buf(), source })?;
    if !metadata.is_dir() {
        return Err(SecretError::NotAFile { path: path.to_path_buf() });
    }
    if metadata.mode() & GROUP_AND_WORLD != 0 {
        return Err(SecretError::TooPermissive {
            path: path.to_path_buf(),
            mode: metadata.mode() & 0o7777,
        });
    }
    if metadata.uid() != euid {
        return Err(SecretError::WrongOwner {
            path: path.to_path_buf(),
            owner: metadata.uid(),
            expected: euid,
        });
    }
    Ok(())
}

fn accept(secret: Secret, reference: &SecretRef) -> Result<Secret, SecretError> {
    let reference = reference.to_string();
    match secret.problem() {
        None => Ok(secret),
        Some(ValueProblem::Empty) => Err(SecretError::Empty { reference }),
        Some(ValueProblem::MultipleLines) => Err(SecretError::MultipleLines { reference }),
        Some(ValueProblem::InvalidCharacters) => Err(SecretError::InvalidCharacters { reference }),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::ffi::OsString;
    use std::fs;
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::{Path, PathBuf};

    use super::Resolver;
    use crate::{SecretError, SecretRef};

    fn resolver_with(variables: &[(&str, &str)]) -> Resolver {
        let table: HashMap<String, OsString> = variables
            .iter()
            .map(|(name, value)| ((*name).to_owned(), OsString::from(*value)))
            .collect();
        Resolver::new(move |name| table.get(name).cloned(), rustix::process::geteuid().as_raw())
    }

    fn file_with(directory: &Path, name: &str, content: &[u8], mode: u32) -> PathBuf {
        let path = directory.join(name);
        fs::write(&path, content).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        path
    }

    fn reference(path: &Path) -> SecretRef {
        SecretRef::File(path.to_path_buf())
    }

    #[test]
    fn an_environment_variable_is_read_when_it_is_used() {
        let resolver = resolver_with(&[("SYSORA_TEST_KEY", "sk-test-0123456789")]);
        let secret = resolver.resolve(&SecretRef::parse("env:SYSORA_TEST_KEY").unwrap()).unwrap();
        assert_eq!(secret.expose_text(), Some("sk-test-0123456789"));
    }

    #[test]
    fn a_missing_or_empty_variable_is_an_error_that_names_the_variable() {
        let resolver = resolver_with(&[("EMPTY", "")]);
        let missing = resolver.resolve(&SecretRef::parse("env:ABSENT").unwrap()).unwrap_err();
        assert!(matches!(&missing, SecretError::MissingEnvironment { name } if name == "ABSENT"));
        assert!(missing.to_string().contains("ABSENT"));
        let empty = resolver.resolve(&SecretRef::parse("env:EMPTY").unwrap()).unwrap_err();
        assert!(matches!(empty, SecretError::Empty { .. }));
    }

    #[test]
    fn a_value_with_a_space_or_a_newline_is_refused_without_showing_it() {
        let resolver = resolver_with(&[
            ("WITH_SPACE", "Bearer sk-secret-value-1"),
            ("WITH_NEWLINE", "sk-secret-value-2\nsecond"),
        ]);
        for (name, hidden) in
            [("WITH_SPACE", "sk-secret-value-1"), ("WITH_NEWLINE", "sk-secret-value-2")]
        {
            let error =
                resolver.resolve(&SecretRef::parse(&format!("env:{name}")).unwrap()).unwrap_err();
            let shown = format!("{error} {error:?}");
            assert!(!shown.contains(hidden), "{shown}");
            assert!(shown.contains(name));
        }
    }

    #[test]
    fn non_utf8_bytes_in_a_variable_are_refused_as_characters_a_key_does_not_have() {
        let table = OsString::from_vec(vec![b'k', 0xff, b'y']);
        let resolver = Resolver::new(move |_| Some(table.clone()), 0);
        let error = resolver.resolve(&SecretRef::Environment("X".to_owned())).unwrap_err();
        assert!(matches!(error, SecretError::InvalidCharacters { .. }));
    }

    #[test]
    fn a_private_file_is_read_and_its_final_newline_dropped() {
        let directory = tempfile::tempdir().unwrap();
        let path = file_with(directory.path(), "key", b"sk-file-0123456789\n", 0o600);
        let secret = resolver_with(&[]).resolve(&reference(&path)).unwrap();
        assert_eq!(secret.expose_text(), Some("sk-file-0123456789"));
        let owner_only_read = file_with(directory.path(), "readonly", b"abc-def-ghi", 0o400);
        assert!(resolver_with(&[]).resolve(&reference(&owner_only_read)).is_ok());
    }

    #[test]
    fn a_file_that_others_can_read_or_write_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        for mode in [0o640, 0o604, 0o644, 0o660, 0o606, 0o666, 0o620, 0o602, 0o610, 0o601] {
            let path =
                file_with(directory.path(), &format!("key-{mode:o}"), b"sk-file-0123456789", mode);
            let error = resolver_with(&[]).resolve(&reference(&path)).unwrap_err();
            assert!(
                matches!(&error, SecretError::TooPermissive { mode: found, .. } if *found == mode),
                "{mode:o}: {error}"
            );
            assert!(error.to_string().contains("chmod 600"), "{error}");
        }
    }

    #[test]
    fn a_file_owned_by_another_user_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        let path = file_with(directory.path(), "key", b"sk-file-0123456789", 0o600);
        let actual = rustix::process::geteuid().as_raw();
        let resolver = Resolver::new(|_| None, actual.wrapping_add(1));
        let error = resolver.resolve(&reference(&path)).unwrap_err();
        assert!(matches!(error, SecretError::WrongOwner { .. }), "{error}");
        assert!(error.to_string().contains(&format!("user {actual}")), "{error}");
    }

    #[test]
    fn a_directory_a_missing_file_and_a_large_file_are_refused() {
        let directory = tempfile::tempdir().unwrap();
        let resolver = resolver_with(&[]);
        let as_directory = resolver.resolve(&reference(directory.path())).unwrap_err();
        assert!(matches!(
            as_directory,
            SecretError::NotAFile { .. } | SecretError::TooPermissive { .. }
        ));
        let missing = resolver.resolve(&reference(&directory.path().join("absent"))).unwrap_err();
        assert!(matches!(missing, SecretError::Open { .. }));
        let large = file_with(directory.path(), "large", &vec![b'a'; 9000], 0o600);
        let error = resolver.resolve(&reference(&large)).unwrap_err();
        assert!(matches!(error, SecretError::TooLarge { limit: 8192, .. }), "{error}");
        let empty = file_with(directory.path(), "empty", b"\n", 0o600);
        assert!(matches!(
            resolver.resolve(&reference(&empty)).unwrap_err(),
            SecretError::Empty { .. }
        ));
        let lines = file_with(directory.path(), "lines", b"one\ntwo\n", 0o600);
        assert!(matches!(
            resolver.resolve(&reference(&lines)).unwrap_err(),
            SecretError::MultipleLines { .. }
        ));
    }

    #[test]
    fn a_symlink_is_judged_by_the_file_it_points_to() {
        let directory = tempfile::tempdir().unwrap();
        let good = file_with(directory.path(), "good", b"sk-file-0123456789", 0o600);
        let bad = file_with(directory.path(), "bad", b"sk-file-0123456789", 0o644);
        let to_good = directory.path().join("to-good");
        let to_bad = directory.path().join("to-bad");
        symlink(&good, &to_good).unwrap();
        symlink(&bad, &to_bad).unwrap();
        let resolver = resolver_with(&[]);
        assert!(resolver.resolve(&reference(&to_good)).is_ok());
        assert!(matches!(
            resolver.resolve(&reference(&to_bad)).unwrap_err(),
            SecretError::TooPermissive { .. }
        ));
    }

    #[test]
    fn a_systemd_credential_comes_from_the_credentials_directory() {
        let directory = tempfile::tempdir().unwrap();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        file_with(directory.path(), "api-key", b"sk-cred-0123456789", 0o400);
        let path = directory.path().to_str().unwrap().to_owned();
        let resolver = resolver_with(&[("CREDENTIALS_DIRECTORY", &path)]);
        let secret = resolver.resolve(&SecretRef::parse("credential:api-key").unwrap()).unwrap();
        assert_eq!(secret.expose_text(), Some("sk-cred-0123456789"));
        let missing = resolver.resolve(&SecretRef::parse("credential:other").unwrap()).unwrap_err();
        assert!(matches!(missing, SecretError::Open { .. }));
    }

    #[test]
    fn credentials_need_a_safe_absolute_directory() {
        let reference = SecretRef::parse("credential:api-key").unwrap();
        let unset = resolver_with(&[]).resolve(&reference).unwrap_err();
        assert!(matches!(unset, SecretError::NoCredentialsDirectory));
        let relative =
            resolver_with(&[("CREDENTIALS_DIRECTORY", "creds")]).resolve(&reference).unwrap_err();
        assert!(matches!(relative, SecretError::NoCredentialsDirectory));
        let open = tempfile::tempdir().unwrap();
        fs::set_permissions(open.path(), fs::Permissions::from_mode(0o755)).unwrap();
        file_with(open.path(), "api-key", b"sk-cred-0123456789", 0o400);
        let path = open.path().to_str().unwrap().to_owned();
        let error =
            resolver_with(&[("CREDENTIALS_DIRECTORY", &path)]).resolve(&reference).unwrap_err();
        assert!(matches!(error, SecretError::TooPermissive { .. }), "{error}");
    }

    #[test]
    fn debug_shows_no_environment() {
        let resolver = resolver_with(&[("SYSORA_TEST_KEY", "sk-test-0123456789")]);
        assert!(!format!("{resolver:?}").contains("0123456789"));
    }
}
