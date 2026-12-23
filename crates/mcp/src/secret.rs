use std::fmt;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use crate::error::McpError;

const MAX_SECRET_BYTES: u64 = 4096;

#[derive(Clone)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Secret([redacted])")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CredentialRef {
    Env(String),
    File(PathBuf),
}

impl CredentialRef {
    pub fn parse(text: &str) -> Result<Self, McpError> {
        if let Some(name) = text.strip_prefix("env:") {
            let valid = !name.is_empty()
                && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
            return if valid {
                Ok(Self::Env(name.to_owned()))
            } else {
                Err(McpError::Credential("the environment variable name is invalid".to_owned()))
            };
        }
        if let Some(path) = text.strip_prefix("file:") {
            let path = PathBuf::from(path);
            return if path.is_absolute() {
                Ok(Self::File(path))
            } else {
                Err(McpError::Credential("the credential file path must be absolute".to_owned()))
            };
        }
        Err(McpError::Credential("a credential reference starts with env: or file:".to_owned()))
    }

    pub fn resolve(&self) -> Result<Secret, McpError> {
        match self {
            Self::Env(name) => std::env::var(name)
                .map(|value| Secret::new(value.trim()))
                .map_err(|_| McpError::Credential(format!("{name} is not set"))),
            Self::File(path) => {
                let metadata = std::fs::metadata(path).map_err(|error| {
                    McpError::Credential(format!("{}: {error}", path.display()))
                })?;
                if !metadata.is_file() || metadata.len() > MAX_SECRET_BYTES {
                    return Err(McpError::Credential(
                        "the credential file is not acceptable".to_owned(),
                    ));
                }
                if metadata.permissions().mode() & 0o077 != 0 {
                    return Err(McpError::Credential(
                        "the credential file is readable by group or others".to_owned(),
                    ));
                }
                let text = std::fs::read_to_string(path)
                    .map_err(|error| McpError::Credential(error.to_string()))?;
                Ok(Secret::new(text.trim()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::{CredentialRef, Secret};

    #[test]
    fn debug_output_never_contains_the_secret() {
        let secret = Secret::new("hunter2-token");
        assert!(!format!("{secret:?}").contains("hunter2"));
        assert_eq!(secret.expose(), "hunter2-token");
    }

    #[test]
    fn references_are_parsed_and_files_must_be_private() {
        assert!(CredentialRef::parse("env:MCP_TOKEN").is_ok());
        for bad in ["env:", "env:A B", "plain", "file:relative", "token:abc"] {
            assert!(CredentialRef::parse(bad).is_err(), "{bad}");
        }
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("token");
        std::fs::write(&path, "abc\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let reference = CredentialRef::parse(&format!("file:{}", path.display())).unwrap();
        assert!(reference.resolve().is_err());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(reference.resolve().unwrap().expose(), "abc");
        std::fs::write(&path, vec![b'x'; 10_000]).unwrap();
        assert!(reference.resolve().is_err());
    }
}
