use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::SandboxError;

pub const MAX_WALL_SECS: u64 = 3600;
pub const MAX_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_ARGV: usize = 256;
pub const MAX_ARG_BYTES: usize = 32 * 1024;
pub const MAX_ENV: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    pub wall_time_secs: u64,
    pub cpu_time_secs: u64,
    pub memory_bytes: u64,
    pub max_processes: u64,
    pub max_open_files: u64,
    pub max_file_bytes: u64,
    pub max_output_bytes: usize,
    pub tmp_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            wall_time_secs: 60,
            cpu_time_secs: 60,
            memory_bytes: 2 * 1024 * 1024 * 1024,
            max_processes: 128,
            max_open_files: 256,
            max_file_bytes: 256 * 1024 * 1024,
            max_output_bytes: 256 * 1024,
            tmp_bytes: 64 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub limits: Limits,
    pub env: BTreeMap<String, String>,
    pub extra_read_only: Vec<PathBuf>,
    pub hostname: String,
}

impl Default for Settings {
    fn default() -> Self {
        let env = [
            ("PATH", "/usr/local/bin:/usr/bin:/bin"),
            ("HOME", "/work"),
            ("LANG", "C.UTF-8"),
            ("TMPDIR", "/tmp"),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect();
        Self {
            limits: Limits::default(),
            env,
            extra_read_only: Vec::new(),
            hostname: "sandbox".to_owned(),
        }
    }
}

fn invalid(reason: impl Into<String>) -> SandboxError {
    SandboxError::InvalidSettings(reason.into())
}

fn valid_env_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        && !name.as_bytes()[0].is_ascii_digit()
}

fn plain_absolute(path: &Path) -> bool {
    path.is_absolute()
        && path.components().all(|part| {
            matches!(part, std::path::Component::RootDir | std::path::Component::Normal(_))
        })
        && !path.to_string_lossy().contains(['\0', ',', ':'])
}

impl Settings {
    pub fn validate(&self) -> Result<(), SandboxError> {
        let limits = &self.limits;
        for (name, value) in [
            ("wall_time_secs", limits.wall_time_secs),
            ("cpu_time_secs", limits.cpu_time_secs),
            ("memory_bytes", limits.memory_bytes),
            ("max_processes", limits.max_processes),
            ("max_open_files", limits.max_open_files),
            ("max_file_bytes", limits.max_file_bytes),
            ("tmp_bytes", limits.tmp_bytes),
        ] {
            if value == 0 {
                return Err(invalid(format!("{name} must be greater than zero")));
            }
        }
        if limits.wall_time_secs > MAX_WALL_SECS {
            return Err(invalid(format!("wall_time_secs is above {MAX_WALL_SECS}")));
        }
        if limits.max_output_bytes == 0 || limits.max_output_bytes > MAX_OUTPUT_BYTES {
            return Err(invalid(format!("max_output_bytes must be 1 to {MAX_OUTPUT_BYTES}")));
        }
        if self.env.len() > MAX_ENV {
            return Err(invalid(format!("more than {MAX_ENV} environment variables")));
        }
        for (name, value) in &self.env {
            if !valid_env_name(name) || value.contains('\0') || value.len() > MAX_ARG_BYTES {
                return Err(invalid(format!("environment variable {name:?} is not acceptable")));
            }
        }
        if !self.env.contains_key("PATH") {
            return Err(invalid("PATH must be set explicitly"));
        }
        for path in &self.extra_read_only {
            if !plain_absolute(path) {
                return Err(invalid(format!("{} is not a plain absolute path", path.display())));
            }
        }
        let host_ok = !self.hostname.is_empty()
            && self.hostname.len() <= 63
            && self.hostname.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
        if !host_ok {
            return Err(invalid("hostname must be 1 to 63 letters, digits or dashes"));
        }
        Ok(())
    }
}

pub(crate) fn validate_argv(argv: &[String]) -> Result<(), SandboxError> {
    if argv.is_empty() || argv.len() > MAX_ARGV {
        return Err(invalid(format!("the command needs 1 to {MAX_ARGV} arguments")));
    }
    for argument in argv {
        if argument.len() > MAX_ARG_BYTES || argument.contains('\0') {
            return Err(invalid("an argument is too long or contains a NUL byte"));
        }
    }
    if argv[0].is_empty() {
        return Err(invalid("the program name is empty"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Settings, validate_argv};

    #[test]
    fn defaults_are_valid_and_limits_are_checked() {
        assert!(Settings::default().validate().is_ok());
        let mut settings = Settings::default();
        settings.limits.wall_time_secs = 0;
        assert!(settings.validate().is_err());
        let mut settings = Settings::default();
        settings.limits.wall_time_secs = 10_000;
        assert!(settings.validate().is_err());
        let mut settings = Settings::default();
        settings.limits.max_output_bytes = 1 << 30;
        assert!(settings.validate().is_err());
    }

    #[test]
    fn environment_and_paths_are_validated() {
        for bad in ["", "1A", "A=B", "A B", "A\0"] {
            let mut settings = Settings::default();
            settings.env.insert(bad.to_owned(), "x".to_owned());
            assert!(settings.validate().is_err(), "{bad:?}");
        }
        let mut settings = Settings::default();
        settings.env.insert("A".to_owned(), "x\0y".to_owned());
        assert!(settings.validate().is_err());
        let mut settings = Settings::default();
        settings.env.remove("PATH");
        assert!(settings.validate().is_err());
        for bad in ["relative", "/a/../b", "/a,b", "/a:b"] {
            let mut settings = Settings::default();
            settings.extra_read_only.push(bad.into());
            assert!(settings.validate().is_err(), "{bad:?}");
        }
        let settings = Settings { hostname: "bad host".to_owned(), ..Settings::default() };
        assert!(settings.validate().is_err());
    }

    #[test]
    fn unknown_settings_keys_are_rejected() {
        let parsed: Result<Settings, _> = serde_json::from_str("{\"network\": true}");
        assert!(parsed.is_err());
        let parsed: Result<Settings, _> = serde_json::from_str("{\"limits\": {\"cpu\": 1}}");
        assert!(parsed.is_err());
    }

    #[test]
    fn commands_are_validated() {
        assert!(validate_argv(&[]).is_err());
        assert!(validate_argv(&[String::new()]).is_err());
        assert!(validate_argv(&["a\0".to_owned()]).is_err());
        assert!(validate_argv(&["/bin/true".to_owned()]).is_ok());
    }
}
