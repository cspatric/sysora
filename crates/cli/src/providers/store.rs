use std::path::{Path, PathBuf};

use sysora_intelligence::ProvidersFile;
use sysora_telemetry::Timestamp;

use crate::init::write_atomically;
use crate::{CliError, Locations};

pub const FILE_NAME: &str = "providers.toml";
const SYSTEM_PATH: &str = "/etc/sysora/providers.toml";

pub(crate) fn system_path() -> PathBuf {
    PathBuf::from(SYSTEM_PATH)
}

pub(crate) fn user_path(locations: &Locations) -> Option<PathBuf> {
    let config = locations.user_config()?;
    Some(config.with_file_name(FILE_NAME))
}

pub(crate) fn find(flag: Option<&Path>, locations: &Locations) -> Option<PathBuf> {
    if let Some(path) = flag {
        return Some(path.to_path_buf());
    }
    user_path(locations).into_iter().chain([system_path()]).find(|path| path.is_file())
}

pub(crate) fn target(flag: Option<&Path>, locations: &Locations) -> PathBuf {
    flag.map(Path::to_path_buf).or_else(|| user_path(locations)).unwrap_or_else(system_path)
}

pub(crate) fn failure(error: impl std::fmt::Display) -> CliError {
    CliError::Providers(error.to_string())
}

pub(crate) fn load(path: Option<&Path>, must_exist: bool) -> Result<ProvidersFile, CliError> {
    let Some(path) = path else { return Ok(ProvidersFile::default()) };
    match std::fs::read_to_string(path) {
        Ok(text) => ProvidersFile::parse(&text)
            .map_err(|error| failure(format!("{}: {error}", path.display()))),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound && !must_exist => {
            Ok(ProvidersFile::default())
        }
        Err(source) => Err(CliError::Write { path: path.to_path_buf(), source }),
    }
}

pub(crate) fn render(file: &ProvidersFile) -> Result<String, CliError> {
    let text = file.to_toml().map_err(failure)?;
    match ProvidersFile::parse(&text) {
        Ok(again) if again == *file => Ok(text),
        _ => Err(CliError::Mismatch),
    }
}

pub(crate) fn save(
    path: &Path,
    file: &ProvidersFile,
    at: Timestamp,
) -> Result<Option<PathBuf>, CliError> {
    let text = render(file)?;
    Ok(write_atomically(path, &text, at)?.backup)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use sysora_intelligence::ProvidersFile;

    use super::{find, load, render, target, user_path};
    use crate::Locations;

    fn user(home: &str) -> Locations {
        Locations::from_lookup(
            |name| (name == "HOME").then(|| std::path::PathBuf::from(home)),
            false,
        )
    }

    #[test]
    fn the_user_file_sits_next_to_the_user_configuration_and_root_has_none() {
        assert_eq!(
            user_path(&user("/home/u")).as_deref(),
            Some(Path::new("/home/u/.config/sysora/providers.toml"))
        );
        let root = Locations::from_lookup(|_| None, true);
        assert_eq!(user_path(&root), None);
        assert_eq!(target(None, &root), Path::new("/etc/sysora/providers.toml"));
    }

    #[test]
    fn the_flag_wins_and_a_missing_default_means_no_file() {
        let flag = Path::new("/tmp/elsewhere.toml");
        assert_eq!(find(Some(flag), &user("/nonexistent-home")), Some(flag.to_path_buf()));
        assert_eq!(target(Some(flag), &user("/h")), flag);
        assert_eq!(find(None, &user("/nonexistent-home")), None);
        assert!(load(None, false).unwrap().providers.is_empty());
        assert!(load(Some(Path::new("/nonexistent/providers.toml")), false).is_ok());
        assert!(load(Some(Path::new("/nonexistent/providers.toml")), true).is_err());
    }

    #[test]
    fn what_is_rendered_reads_back_as_the_same_file() {
        let file = ProvidersFile::default();
        assert_eq!(ProvidersFile::parse(&render(&file).unwrap()).unwrap(), file);
    }
}
