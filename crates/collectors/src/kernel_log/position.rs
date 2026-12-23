use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

const MAGIC: &str = "sysora-kernel-log-position 1";
const MAX_BYTES: u64 = 256;
const MAX_BOOT_ID_BYTES: usize = 64;

fn temporary(path: &Path) -> PathBuf {
    let mut name = path.file_name().map(std::ffi::OsString::from).unwrap_or_default();
    name.push(".tmp");
    path.with_file_name(name)
}

pub(crate) fn load(path: &Path, boot_id: &str) -> Option<u64> {
    let mut text = String::new();
    File::open(path).ok()?.take(MAX_BYTES + 1).read_to_string(&mut text).ok()?;
    if u64::try_from(text.len()).ok()? > MAX_BYTES {
        return None;
    }
    let mut lines = text.lines();
    if lines.next()? != MAGIC || lines.next()? != boot_id {
        return None;
    }
    let sequence = lines.next()?.parse().ok()?;
    lines.next().is_none().then_some(sequence)
}

pub(crate) fn store(path: &Path, boot_id: &str, sequence: u64) -> io::Result<()> {
    if boot_id.len() > MAX_BOOT_ID_BYTES || boot_id.contains('\n') {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "the boot id cannot be stored"));
    }
    let staging = temporary(path);
    let mut file =
        OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&staging)?;
    let written = file
        .write_all(format!("{MAGIC}\n{boot_id}\n{sequence}\n").as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    match written.and_then(|()| fs::rename(&staging, path)) {
        Ok(()) => Ok(()),
        Err(error) => {
            fs::remove_file(&staging).ok();
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use super::{load, store, temporary};

    const BOOT: &str = "d0e5d6aa-0000-4000-8000-000000000001";

    #[test]
    fn a_stored_position_is_loaded_for_the_same_boot_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("position");
        store(&path, BOOT, 4_242).unwrap();
        assert_eq!(load(&path, BOOT), Some(4_242));
        assert_eq!(load(&path, "another-boot"), None);
        store(&path, BOOT, u64::MAX).unwrap();
        assert_eq!(load(&path, BOOT), Some(u64::MAX));
    }

    #[test]
    fn the_file_is_private_and_no_staging_file_is_left() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("position");
        store(&path, BOOT, 1).unwrap();
        store(&path, BOOT, 2).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(!temporary(&path).exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_missing_directory_is_an_error_and_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("absent").join("position");
        assert!(store(&path, BOOT, 1).is_err());
        assert!(!dir.path().join("absent").exists());
        assert_eq!(load(&path, BOOT), None);
    }

    #[test]
    fn damaged_files_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("position");
        let good = format!("sysora-kernel-log-position 1\n{BOOT}\n7\n");
        fs::write(&path, &good).unwrap();
        assert_eq!(load(&path, BOOT), Some(7));
        let cases = [
            String::new(),
            "garbage".to_owned(),
            format!("sysora-kernel-log-position 2\n{BOOT}\n7\n"),
            format!("sysora-kernel-log-position 1\n{BOOT}\n"),
            format!("sysora-kernel-log-position 1\n{BOOT}\nseven\n"),
            format!("sysora-kernel-log-position 1\n{BOOT}\n-7\n"),
            format!("sysora-kernel-log-position 1\n{BOOT}\n99999999999999999999999\n"),
            format!("{good}extra\n"),
            format!("sysora-kernel-log-position 1\n{BOOT}\n7\n{}", "x".repeat(1_000)),
            "\u{0}\u{1}\u{2}".to_owned(),
        ];
        for case in cases {
            fs::write(&path, &case).unwrap();
            assert_eq!(load(&path, BOOT), None, "{case:?}");
        }
        fs::write(&path, [0xff_u8, 0xfe, 0x00]).unwrap();
        assert_eq!(load(&path, BOOT), None);
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert_eq!(load(&path, BOOT), None);
    }

    #[test]
    fn a_boot_id_that_cannot_be_written_back_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("position");
        assert!(store(&path, "a\nb", 1).is_err());
        assert!(store(&path, &"x".repeat(65), 1).is_err());
        assert!(!path.exists());
    }
}
