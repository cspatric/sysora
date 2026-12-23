use std::path::{Path, PathBuf};
use std::time::Duration;

use sysora_provider::{ErrorKind, ProviderError};

pub const DEFAULT_STARTUP_TIMEOUT: Duration = Duration::from_secs(120);
pub const DEFAULT_COOLDOWN: Duration = Duration::from_secs(30);
pub const DEFAULT_STOP_GRACE: Duration = Duration::from_secs(5);
pub const DEFAULT_MAX_FAILURES: u32 = 3;
pub const DEFAULT_OPEN_FILES: u64 = 256;
pub const MAX_ALIAS_LENGTH: usize = 64;

#[derive(Clone, Debug)]
pub struct GgufConfig {
    pub binary: PathBuf,
    pub model_file: PathBuf,
    pub model_sha256: String,
    pub alias: String,
    pub context_size: Option<u32>,
    pub threads: Option<u32>,
    pub startup_timeout: Duration,
    pub max_failures: u32,
    pub cooldown: Duration,
    pub stop_grace: Duration,
    pub max_open_files: u64,
    pub max_address_space: Option<u64>,
    pub runtime_dir: Option<PathBuf>,
}

fn misconfigured(message: impl Into<String>) -> ProviderError {
    ProviderError::new(ErrorKind::Misconfigured, message)
}

pub fn valid_digest(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn valid_alias(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_ALIAS_LENGTH
        && !text.starts_with('-')
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':'))
}

fn absolute(path: &Path, what: &str) -> Result<(), ProviderError> {
    if path.is_absolute() {
        Ok(())
    } else {
        Err(misconfigured(format!("{what} must be an absolute path")))
    }
}

impl GgufConfig {
    pub fn new(
        binary: impl Into<PathBuf>,
        model_file: impl Into<PathBuf>,
        model_sha256: impl Into<String>,
        alias: impl Into<String>,
    ) -> Self {
        Self {
            binary: binary.into(),
            model_file: model_file.into(),
            model_sha256: model_sha256.into(),
            alias: alias.into(),
            context_size: None,
            threads: None,
            startup_timeout: DEFAULT_STARTUP_TIMEOUT,
            max_failures: DEFAULT_MAX_FAILURES,
            cooldown: DEFAULT_COOLDOWN,
            stop_grace: DEFAULT_STOP_GRACE,
            max_open_files: DEFAULT_OPEN_FILES,
            max_address_space: None,
            runtime_dir: None,
        }
    }

    pub fn validate(&self) -> Result<(), ProviderError> {
        absolute(&self.binary, "the llama-server binary")?;
        absolute(&self.model_file, "the model file")?;
        if let Some(directory) = &self.runtime_dir {
            absolute(directory, "the runtime directory")?;
        }
        if !valid_digest(&self.model_sha256) {
            return Err(misconfigured(
                "the pinned model digest must be 64 hexadecimal characters (SHA-256)",
            ));
        }
        if !valid_alias(&self.alias) {
            return Err(misconfigured(
                "the model name is 1 to 64 letters, digits, dots, dashes, underscores or colons",
            ));
        }
        if self.context_size == Some(0) || self.threads == Some(0) {
            return Err(misconfigured("the context size and the thread count must be positive"));
        }
        if self.startup_timeout < Duration::from_secs(1)
            || self.startup_timeout > Duration::from_secs(3600)
        {
            return Err(misconfigured("the startup timeout is between 1 second and 1 hour"));
        }
        if self.stop_grace < Duration::from_millis(100) || self.stop_grace > Duration::from_secs(60)
        {
            return Err(misconfigured(
                "the stop grace period is between 100 milliseconds and 60 seconds",
            ));
        }
        if self.max_failures == 0 {
            return Err(misconfigured("the failure limit before a cooldown must be at least 1"));
        }
        if self.max_open_files < 16 {
            return Err(misconfigured("the open file limit must be at least 16"));
        }
        if self.max_address_space.is_some_and(|bytes| bytes < 64 * 1024 * 1024) {
            return Err(misconfigured("the address space limit must be at least 64 MiB"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sysora_provider::ErrorKind;

    use super::{GgufConfig, valid_alias, valid_digest};

    type Mutation = Box<dyn Fn(&mut GgufConfig)>;

    const DIGEST: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn config() -> GgufConfig {
        GgufConfig::new("/opt/llama/llama-server", "/models/m.gguf", DIGEST, "local-model")
    }

    #[test]
    fn a_complete_configuration_is_valid_and_has_bounded_defaults() {
        let config = config();
        assert!(config.validate().is_ok());
        assert_eq!(config.startup_timeout, Duration::from_secs(120));
        assert_eq!(config.max_failures, 3);
        assert_eq!(config.stop_grace, Duration::from_secs(5));
        assert_eq!(config.max_open_files, 256);
        assert!(config.max_address_space.is_none());
    }

    #[test]
    fn every_invalid_field_is_refused_with_a_configuration_error() {
        let mutations: Vec<Mutation> = vec![
            Box::new(|c| c.binary = "llama-server".into()),
            Box::new(|c| c.model_file = "m.gguf".into()),
            Box::new(|c| c.runtime_dir = Some("run".into())),
            Box::new(|c| c.model_sha256 = "abc".to_owned()),
            Box::new(|c| c.model_sha256 = "g".repeat(64)),
            Box::new(|c| c.alias = String::new()),
            Box::new(|c| c.alias = "has space".to_owned()),
            Box::new(|c| c.alias = "--flag".to_owned()),
            Box::new(|c| c.alias = "a".repeat(65)),
            Box::new(|c| c.context_size = Some(0)),
            Box::new(|c| c.threads = Some(0)),
            Box::new(|c| c.startup_timeout = Duration::from_millis(10)),
            Box::new(|c| c.startup_timeout = Duration::from_secs(7200)),
            Box::new(|c| c.max_failures = 0),
            Box::new(|c| c.stop_grace = Duration::from_millis(1)),
            Box::new(|c| c.stop_grace = Duration::from_secs(61)),
            Box::new(|c| c.max_open_files = 4),
            Box::new(|c| c.max_address_space = Some(1024)),
        ];
        for (index, mutate) in mutations.iter().enumerate() {
            let mut bad = config();
            mutate(&mut bad);
            let error = bad.validate().unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Misconfigured, "case {index}");
        }
    }

    #[test]
    fn digests_and_names_follow_their_alphabets() {
        assert!(valid_digest(DIGEST));
        assert!(valid_digest(&DIGEST.to_ascii_uppercase()));
        assert!(!valid_digest(&DIGEST[1..]));
        assert!(valid_alias("llama-3.1_8b:q4"));
        assert!(!valid_alias("a/b"));
        assert!(!valid_alias("a\nb"));
    }
}
