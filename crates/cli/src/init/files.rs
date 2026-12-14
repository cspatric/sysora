use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use sysora_telemetry::Timestamp;

use crate::{CliError, render};

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Written {
    pub backup: Option<PathBuf>,
}

pub(crate) fn write(path: &Path, text: &str, at: Timestamp) -> Result<Written, CliError> {
    write_file(path, text, at)
        .map_err(|source| CliError::Write { path: path.to_path_buf(), source })
}

pub(crate) fn backup_path(path: &Path, at: Timestamp) -> PathBuf {
    let stamp = render::utc(at).replace(['-', ':'], "").replace(' ', "-");
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".bak-{}", stamp.trim_end_matches('Z')));
    path.with_file_name(name)
}

fn write_file(path: &Path, text: &str, at: Timestamp) -> io::Result<Written> {
    let directory = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    fs::create_dir_all(directory)?;
    let backup = if path.is_file() {
        let backup = backup_path(path, at);
        fs::copy(path, &backup)?;
        Some(backup)
    } else {
        None
    };
    let staging = staging_path(directory, path);
    let result = stage(&staging, text).and_then(|()| fs::rename(&staging, path));
    if result.is_err() {
        let _ = fs::remove_file(&staging);
    }
    result?;
    Ok(Written { backup })
}

fn staging_path(directory: &Path, path: &Path) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    directory.join(format!(".{name}.tmp-{}", std::process::id()))
}

fn stage(staging: &Path, text: &str) -> io::Result<()> {
    let _ = fs::remove_file(staging);
    let mut file = File::create_new(staging)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use sysora_telemetry::Timestamp;

    use super::{backup_path, write};
    use crate::CliError;

    fn at() -> Timestamp {
        Timestamp::from_unix_millis(1_797_267_000_000)
    }

    #[test]
    fn a_new_file_is_written_with_its_missing_directories() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a/b/sysora.toml");
        let written = write(&path, "[agent]\n", at()).unwrap();
        assert_eq!(written.backup, None);
        assert_eq!(fs::read_to_string(&path).unwrap(), "[agent]\n");
    }

    #[test]
    fn an_existing_file_is_kept_as_a_backup_before_it_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sysora.toml");
        fs::write(&path, "old\n").unwrap();
        let written = write(&path, "new\n", at()).unwrap();
        let backup = written.backup.unwrap();
        assert_eq!(fs::read_to_string(&backup).unwrap(), "old\n");
        assert_eq!(fs::read_to_string(&path).unwrap(), "new\n");
        assert_eq!(backup, backup_path(&path, at()));
    }

    #[test]
    fn the_backup_name_carries_the_utc_time() {
        let path = std::path::Path::new("/etc/sysora/sysora.toml");
        let backup = backup_path(path, at());
        assert_eq!(backup, std::path::Path::new("/etc/sysora/sysora.toml.bak-20261214-165000"));
    }

    #[test]
    fn no_staging_file_is_left_behind() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sysora.toml");
        write(&path, "x\n", at()).unwrap();
        let names: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["sysora.toml"]);
    }

    #[test]
    fn an_unwritable_directory_is_an_error_that_names_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let locked = dir.path().join("locked");
        fs::create_dir(&locked).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
        let path = locked.join("sysora.toml");
        let outcome = write(&path, "x\n", at());
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
        match outcome {
            Err(CliError::Write { path: reported, .. }) => assert_eq!(reported, path),
            Ok(_) => assert!(rustix::process::geteuid().is_root(), "writing should have failed"),
            Err(other) => panic!("unexpected error {other}"),
        }
    }
}
