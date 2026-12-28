use std::fmt;
use std::path::{Path, PathBuf};

use serde::de::{self, Deserialize, Deserializer};
use serde::{Serialize, Serializer};

use crate::error::ReferenceError;

const MAX_REFERENCE_BYTES: usize = 4096;
const MAX_ENVIRONMENT_NAME: usize = 255;
const MAX_CREDENTIAL_NAME: usize = 128;
const COMMAND_KINDS: [&str; 6] = ["command", "exec", "cmd", "shell", "run", "sh"];

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SecretRef {
    Environment(String),
    File(PathBuf),
    Credential(String),
}

impl SecretRef {
    pub fn parse(text: &str) -> Result<Self, ReferenceError> {
        if text.len() > MAX_REFERENCE_BYTES {
            return Err(ReferenceError::TooLong { limit: MAX_REFERENCE_BYTES });
        }
        let Some((kind, rest)) = text.split_once(':') else {
            return Err(ReferenceError::NotAReference);
        };
        match kind {
            "env" => parse_environment(rest),
            "file" => parse_file(rest),
            "credential" => parse_credential(rest),
            "keyring" => Err(ReferenceError::KeyringUnsupported),
            other if COMMAND_KINDS.contains(&other) => Err(ReferenceError::CommandUnsupported),
            _ => Err(ReferenceError::NotAReference),
        }
    }

    pub fn file(path: impl Into<PathBuf>) -> Result<Self, ReferenceError> {
        let path = path.into();
        validate_file(&path)?;
        Ok(Self::File(path))
    }

    pub fn is_file(&self) -> bool {
        matches!(self, Self::File(_))
    }
}

fn parse_environment(name: &str) -> Result<SecretRef, ReferenceError> {
    let first = name.chars().next();
    let starts_well =
        first.is_some_and(|character| character.is_ascii_alphabetic() || character == '_');
    let all_well =
        name.chars().all(|character| character.is_ascii_alphanumeric() || character == '_');
    if !starts_well || !all_well || name.len() > MAX_ENVIRONMENT_NAME {
        return Err(ReferenceError::InvalidEnvironmentName);
    }
    Ok(SecretRef::Environment(name.to_owned()))
}

fn validate_file(path: &Path) -> Result<(), ReferenceError> {
    if !path.is_absolute() || path.to_string_lossy().contains('\0') {
        return Err(ReferenceError::RelativePath);
    }
    Ok(())
}

fn parse_file(path: &str) -> Result<SecretRef, ReferenceError> {
    let path = PathBuf::from(path);
    validate_file(&path)?;
    Ok(SecretRef::File(path))
}

pub(crate) fn valid_credential_name(name: &str) -> bool {
    let first_ok = name.chars().next().is_some_and(|character| character.is_ascii_alphanumeric());
    let rest_ok = name
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_'));
    first_ok && rest_ok && name.len() <= MAX_CREDENTIAL_NAME && !name.contains("..")
}

fn parse_credential(name: &str) -> Result<SecretRef, ReferenceError> {
    if !valid_credential_name(name) {
        return Err(ReferenceError::InvalidCredentialName);
    }
    Ok(SecretRef::Credential(name.to_owned()))
}

impl fmt::Display for SecretRef {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Environment(name) => write!(formatter, "env:{name}"),
            Self::File(path) => write!(formatter, "file:{}", path.display()),
            Self::Credential(name) => write!(formatter, "credential:{name}"),
        }
    }
}

impl Serialize for SecretRef {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for SecretRef {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Reference;

        impl de::Visitor<'_> for Reference {
            type Value = SecretRef;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(
                    "a secret reference: env:NAME, file:/absolute/path or credential:NAME",
                )
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<SecretRef, E> {
                SecretRef::parse(value).map_err(E::custom)
            }
        }

        deserializer.deserialize_str(Reference)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::SecretRef;
    use crate::ReferenceError;

    #[test]
    fn the_three_kinds_parse_and_print_back_the_same() {
        for text in
            ["env:ANTHROPIC_API_KEY", "file:/etc/sysora/secrets/key", "credential:api-key.1"]
        {
            let parsed = SecretRef::parse(text).unwrap();
            assert_eq!(parsed.to_string(), text);
            assert_eq!(SecretRef::parse(&parsed.to_string()).unwrap(), parsed);
        }
        assert_eq!(SecretRef::parse("file:/a/b").unwrap(), SecretRef::File(PathBuf::from("/a/b")));
    }

    #[test]
    fn environment_names_are_strict() {
        for bad in ["env:", "env:1ABC", "env:A-B", "env:A B", "env:A=B", "env:A:B", "env:$HOME"] {
            assert!(
                matches!(SecretRef::parse(bad), Err(ReferenceError::InvalidEnvironmentName)),
                "{bad}"
            );
        }
        assert!(SecretRef::parse("env:_X9").is_ok());
        let long = format!("env:{}", "A".repeat(256));
        assert!(matches!(SecretRef::parse(&long), Err(ReferenceError::InvalidEnvironmentName)));
    }

    #[test]
    fn files_must_be_absolute() {
        for bad in ["file:", "file:key", "file:./key", "file:~/key", "file:../key"] {
            assert!(matches!(SecretRef::parse(bad), Err(ReferenceError::RelativePath)), "{bad}");
        }
        assert!(SecretRef::file("relative").is_err());
        assert!(SecretRef::file("/abs/key").is_ok());
    }

    #[test]
    fn credential_names_cannot_leave_the_directory() {
        for bad in [
            "credential:",
            "credential:a/b",
            "credential:..",
            "credential:a..b",
            "credential:.hidden",
            "credential:/abs",
        ] {
            assert!(
                matches!(SecretRef::parse(bad), Err(ReferenceError::InvalidCredentialName)),
                "{bad}"
            );
        }
    }

    #[test]
    fn unsupported_kinds_say_what_to_use_instead() {
        let keyring = SecretRef::parse("keyring:sysora/anthropic").unwrap_err();
        assert!(keyring.to_string().contains("not supported"), "{keyring}");
        for kind in ["command", "exec", "cmd", "shell", "run", "sh"] {
            let error = SecretRef::parse(&format!("{kind}:pass show key")).unwrap_err();
            assert!(matches!(error, ReferenceError::CommandUnsupported), "{kind}");
            assert!(error.to_string().contains("no reference that runs a command"));
        }
    }

    #[test]
    fn a_literal_key_is_never_taken_for_a_reference_or_echoed() {
        let literals = [
            "sk-ant-api03-ABCDEFGHIJKLMNOPQRSTUVWXYZ",
            "AKIAIOSFODNN7EXAMPLE",
            "user:hunter2hunter2",
            "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abc",
            "",
        ];
        for literal in literals {
            let error = SecretRef::parse(literal).unwrap_err();
            let shown = format!("{error} {error:?}");
            for fragment in literal.split([':', '.', '/']).filter(|part| part.len() >= 6) {
                assert!(!shown.contains(fragment), "{literal}: {shown}");
            }
        }
    }

    #[test]
    fn a_reference_is_a_string_in_serde_formats() {
        #[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
        struct Holder {
            secret: SecretRef,
        }
        let holder: Holder = toml::from_str("secret = \"env:KEY\"").unwrap();
        assert_eq!(holder.secret, SecretRef::Environment("KEY".to_owned()));
        assert_eq!(toml::to_string(&holder).unwrap(), "secret = \"env:KEY\"\n");
        assert!(toml::from_str::<Holder>("secret = \"sk-live-0123456789abcdef\"").is_err());
        let as_json = serde_json::to_string(&holder).unwrap();
        assert_eq!(as_json, "{\"secret\":\"env:KEY\"}");
    }

    #[test]
    fn a_very_long_reference_is_refused() {
        let long = format!("file:/{}", "a".repeat(5000));
        assert!(matches!(SecretRef::parse(&long), Err(ReferenceError::TooLong { .. })));
    }
}
