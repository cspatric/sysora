use std::path::{Path, PathBuf};

use sysora_telemetry::Timestamp;

use crate::render;

pub(crate) fn backup_path(path: &Path, at: Timestamp) -> PathBuf {
    let stamp = render::utc(at).replace(['-', ':'], "").replace(' ', "-");
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".bak-{}", stamp.trim_end_matches('Z')));
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use sysora_telemetry::Timestamp;

    use super::backup_path;

    fn at() -> Timestamp {
        Timestamp::from_unix_millis(1_797_267_000_000)
    }

    #[test]
    fn the_backup_name_carries_the_utc_time() {
        let path = Path::new("/etc/sysora/sysora.toml");
        let backup = backup_path(path, at());
        assert_eq!(backup, Path::new("/etc/sysora/sysora.toml.bak-20261214-165000"));
    }

    #[test]
    fn a_directory_gets_the_same_suffix() {
        let backup = backup_path(Path::new("/usr/share/sysora/models"), at());
        assert_eq!(backup, Path::new("/usr/share/sysora/models.bak-20261214-165000"));
    }
}
