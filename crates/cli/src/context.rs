use std::fmt;
use std::path::{Path, PathBuf};

use sysora_agent::{Config, ConfigError};

pub const DEFAULT_CONFIG_PATH: &str = "/etc/sysora/sysora.toml";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfigSource {
    File(PathBuf),
    Defaults,
}

impl fmt::Display for ConfigSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File(path) => write!(formatter, "{}", path.display()),
            Self::Defaults => formatter.write_str("built-in defaults"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Context {
    pub config: Config,
    pub source: ConfigSource,
}

impl Context {
    pub fn load(explicit: Option<&Path>) -> Result<Self, ConfigError> {
        Self::load_with_fallback(explicit, Path::new(DEFAULT_CONFIG_PATH))
    }

    pub fn load_with_fallback(
        explicit: Option<&Path>,
        fallback: &Path,
    ) -> Result<Self, ConfigError> {
        match explicit {
            Some(path) => Self::from_file(path),
            None if fallback.is_file() => Self::from_file(fallback),
            None => Ok(Self { config: Config::default(), source: ConfigSource::Defaults }),
        }
    }

    fn from_file(path: &Path) -> Result<Self, ConfigError> {
        let config = Config::load(path)?;
        Ok(Self { config, source: ConfigSource::File(path.to_path_buf()) })
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use sysora_agent::{Config, ConfigError};

    use super::{ConfigSource, Context};

    #[test]
    fn without_any_file_the_defaults_apply() {
        let dir = tempfile::tempdir().unwrap();
        let context = Context::load_with_fallback(None, &dir.path().join("absent.toml")).unwrap();
        assert_eq!(context.source, ConfigSource::Defaults);
        assert_eq!(context.config, Config::default());
        assert_eq!(context.source.to_string(), "built-in defaults");
    }

    #[test]
    fn an_existing_fallback_is_used_when_nothing_is_given() {
        let dir = tempfile::tempdir().unwrap();
        let fallback = dir.path().join("sysora.toml");
        fs::write(&fallback, "[agent]\ninterval = \"20s\"\n").unwrap();
        let context = Context::load_with_fallback(None, &fallback).unwrap();
        assert_eq!(context.source, ConfigSource::File(fallback));
        assert_eq!(context.config.agent.interval.as_secs(), 20);
    }

    #[test]
    fn an_explicit_path_wins_over_the_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let fallback = dir.path().join("fallback.toml");
        let explicit = dir.path().join("explicit.toml");
        fs::write(&fallback, "[agent]\ninterval = \"20s\"\n").unwrap();
        fs::write(&explicit, "[agent]\ninterval = \"30s\"\n").unwrap();
        let context = Context::load_with_fallback(Some(&explicit), &fallback).unwrap();
        assert_eq!(context.config.agent.interval.as_secs(), 30);
    }

    #[test]
    fn an_explicit_path_that_does_not_exist_is_an_error() {
        let error = Context::load_with_fallback(
            Some(Path::new("/nonexistent/sysora.toml")),
            Path::new("/x"),
        )
        .unwrap_err();
        assert!(matches!(error, ConfigError::Read { .. }));
    }

    #[test]
    fn an_invalid_file_is_reported_not_replaced_by_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.toml");
        fs::write(&path, "[agent]\ninterval = \"0s\"\n").unwrap();
        let error = Context::load_with_fallback(Some(&path), Path::new("/x")).unwrap_err();
        assert!(matches!(error, ConfigError::Invalid(_)));
    }
}
