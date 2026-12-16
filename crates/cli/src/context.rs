use std::fmt;
use std::path::{Path, PathBuf};

use sysora_agent::{Config, ConfigError, ModelsConfig};

use crate::locations::Locations;

pub const DEFAULT_CONFIG_PATH: &str = "/etc/sysora/sysora.toml";
const BUNDLED_MODELS: [&str; 3] = ["share", "sysora", "models"];
const PACK_MANIFEST: &str = "manifest.toml";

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
        let context =
            Self::load_with_candidates(explicit, &Locations::from_process().config_candidates())?;
        Ok(context.with_bundled_models(std::env::current_exe().ok().as_deref()))
    }

    #[must_use]
    pub fn with_bundled_models(mut self, executable: Option<&Path>) -> Self {
        self.config.models = with_bundled_pack(self.config.models, executable);
        self
    }

    pub fn load_with_fallback(
        explicit: Option<&Path>,
        fallback: &Path,
    ) -> Result<Self, ConfigError> {
        Self::load_with_candidates(explicit, &[fallback.to_path_buf()])
    }

    pub fn load_with_candidates(
        explicit: Option<&Path>,
        candidates: &[PathBuf],
    ) -> Result<Self, ConfigError> {
        if let Some(path) = explicit {
            return Self::from_file(path);
        }
        match candidates.iter().find(|candidate| candidate.is_file()) {
            Some(path) => Self::from_file(path),
            None => Ok(Self { config: Config::default(), source: ConfigSource::Defaults }),
        }
    }

    fn from_file(path: &Path) -> Result<Self, ConfigError> {
        let config = Config::load(path)?;
        Ok(Self { config, source: ConfigSource::File(path.to_path_buf()) })
    }
}

pub fn bundled_models_dir(executable: &Path) -> Option<PathBuf> {
    let prefix = executable.parent()?.parent()?;
    Some(BUNDLED_MODELS.iter().fold(prefix.to_path_buf(), |path, part| path.join(part)))
}

#[must_use]
pub fn with_bundled_pack(mut models: ModelsConfig, executable: Option<&Path>) -> ModelsConfig {
    let default = ModelsConfig::default().dir;
    if models.dir != default || default.exists() {
        return models;
    }
    if let Some(bundled) = executable
        .and_then(bundled_models_dir)
        .filter(|bundled| bundled.join(PACK_MANIFEST).is_file())
    {
        models.dir = bundled;
    }
    models
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use sysora_agent::{Config, ConfigError, ModelsConfig};

    use super::{ConfigSource, Context, bundled_models_dir, with_bundled_pack};

    fn packaged(root: &Path) -> std::path::PathBuf {
        let models = root.join("share/sysora/models");
        fs::create_dir_all(&models).unwrap();
        fs::write(models.join("manifest.toml"), "schema = 1\n").unwrap();
        fs::create_dir_all(root.join("bin")).unwrap();
        root.join("bin/sysora")
    }

    #[test]
    fn the_bundled_pack_sits_under_the_prefix_of_the_executable() {
        assert_eq!(
            bundled_models_dir(Path::new("/opt/pkg/bin/sysora")).unwrap(),
            Path::new("/opt/pkg/share/sysora/models")
        );
        assert!(bundled_models_dir(Path::new("/sysora")).is_none());
    }

    #[test]
    fn a_pack_next_to_the_executable_replaces_a_missing_default() {
        if ModelsConfig::default().dir.exists() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let executable = packaged(root.path());
        let context = Context::load_with_candidates(None, &[]).unwrap();
        let resolved = context.with_bundled_models(Some(&executable));
        assert_eq!(resolved.config.models.dir, root.path().join("share/sysora/models"));
    }

    #[test]
    fn the_pack_lookup_can_be_applied_to_the_models_section_alone() {
        if ModelsConfig::default().dir.exists() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let executable = packaged(root.path());
        let resolved = with_bundled_pack(ModelsConfig::default(), Some(&executable));
        assert_eq!(resolved.dir, root.path().join("share/sysora/models"));
        let unchanged = with_bundled_pack(ModelsConfig::default(), None);
        assert_eq!(unchanged.dir, ModelsConfig::default().dir);
    }

    #[test]
    fn a_configured_directory_is_never_replaced() {
        let root = tempfile::tempdir().unwrap();
        let executable = packaged(root.path());
        let path = root.path().join("sysora.toml");
        fs::write(&path, "[models]\ndir = \"/srv/models\"\n").unwrap();
        let context = Context::load_with_candidates(Some(&path), &[]).unwrap();
        let resolved = context.with_bundled_models(Some(&executable));
        assert_eq!(resolved.config.models.dir, Path::new("/srv/models"));
    }

    #[test]
    fn a_prefix_without_a_manifest_keeps_the_default() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("share/sysora/models")).unwrap();
        let context = Context::load_with_candidates(None, &[]).unwrap();
        let resolved = context.with_bundled_models(Some(&root.path().join("bin/sysora")));
        assert_eq!(resolved.config.models.dir, ModelsConfig::default().dir);
    }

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
    fn the_first_existing_candidate_is_used() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("user.toml");
        let system = dir.path().join("system.toml");
        fs::write(&system, "[agent]\ninterval = \"20s\"\n").unwrap();
        let candidates = [missing.clone(), system.clone()];
        let context = Context::load_with_candidates(None, &candidates).unwrap();
        assert_eq!(context.source, ConfigSource::File(system));
        fs::write(&missing, "[agent]\ninterval = \"30s\"\n").unwrap();
        let context = Context::load_with_candidates(None, &candidates).unwrap();
        assert_eq!(context.source, ConfigSource::File(missing));
        assert_eq!(context.config.agent.interval.as_secs(), 30);
    }

    #[test]
    fn a_broken_first_candidate_is_an_error_and_does_not_fall_through() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("user.toml");
        let system = dir.path().join("system.toml");
        fs::write(&user, "[agent]\ninterval = \"0s\"\n").unwrap();
        fs::write(&system, "[agent]\ninterval = \"20s\"\n").unwrap();
        let error = Context::load_with_candidates(None, &[user, system]).unwrap_err();
        assert!(matches!(error, ConfigError::Invalid(_)));
    }

    #[test]
    fn no_candidate_at_all_means_the_defaults() {
        let context = Context::load_with_candidates(None, &[]).unwrap();
        assert_eq!(context.source, ConfigSource::Defaults);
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
