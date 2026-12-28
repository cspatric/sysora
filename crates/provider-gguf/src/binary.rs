use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

use sysora_provider::{ErrorKind, ProviderError};

fn refuse(message: &str) -> ProviderError {
    ProviderError::new(ErrorKind::Misconfigured, message)
}

pub fn check(path: &Path, euid: u32) -> Result<(), ProviderError> {
    let metadata = fs::metadata(path)
        .map_err(|_| refuse("the llama-server binary cannot be read: check the path"))?;
    if !metadata.is_file() {
        return Err(refuse("the llama-server path is not a regular file"));
    }
    let mode = metadata.permissions().mode();
    if mode & 0o111 == 0 {
        return Err(refuse("the llama-server binary is not executable"));
    }
    if mode & 0o022 != 0 {
        return Err(refuse(
            "the llama-server binary can be modified by its group or by everyone: tighten its permissions",
        ));
    }
    if metadata.uid() != euid && metadata.uid() != 0 {
        return Err(refuse(
            "the llama-server binary belongs to neither this user nor root: refusing to run it",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use sysora_provider::ErrorKind;

    use super::check;

    fn euid() -> u32 {
        rustix::process::geteuid().as_raw()
    }

    fn binary(mode: u32) -> (tempfile::TempDir, std::path::PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("llama-server");
        std::fs::write(&path, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        (directory, path)
    }

    #[test]
    fn an_executable_file_of_this_user_that_nobody_else_can_change_passes() {
        for mode in [0o700, 0o755, 0o750, 0o555] {
            let (_directory, path) = binary(mode);
            assert!(check(&path, euid()).is_ok(), "{mode:o}");
        }
    }

    #[test]
    fn writable_by_others_not_executable_missing_or_foreign_files_are_refused() {
        for mode in [0o775, 0o757, 0o777, 0o600, 0o644] {
            let (_directory, path) = binary(mode);
            let error = check(&path, euid()).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Misconfigured, "{mode:o}");
        }
        let (directory, path) = binary(0o755);
        assert!(check(&directory.path().join("absent"), euid()).is_err());
        assert!(check(directory.path(), euid()).is_err());
        if euid() != 0 {
            let error = check(&path, euid() + 1).unwrap_err();
            assert!(error.message().contains("neither this user nor root"), "{error}");
        }
    }
}
