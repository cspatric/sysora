use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::egress::{DestinationError, EgressPolicy, Rule};

pub const MIN_ENTROPY_LENGTH: usize = 16;
pub const MAX_ENTROPY_LENGTH: usize = 256;
pub const MIN_ENTROPY_THRESHOLD: f64 = 2.0;
pub const MAX_ENTROPY_THRESHOLD: f64 = 6.0;
pub const MAX_EXTRA_KEYS: usize = 64;
pub const MAX_KEY_LENGTH: usize = 64;
pub const MAX_DESTINATIONS: usize = 256;

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[allow(clippy::struct_excessive_bools)]
pub struct PrivacySettings {
    pub external_upload: bool,
    pub redact_secrets: bool,
    pub mask_ip_addresses: bool,
    pub mask_emails: bool,
    pub high_entropy: bool,
    pub entropy_min_length: usize,
    pub entropy_threshold: f64,
    pub extra_secret_keys: Vec<String>,
    pub allowed_destinations: Vec<String>,
}

impl Default for PrivacySettings {
    fn default() -> Self {
        Self {
            external_upload: false,
            redact_secrets: true,
            mask_ip_addresses: false,
            mask_emails: false,
            high_entropy: true,
            entropy_min_length: 28,
            entropy_threshold: 4.0,
            extra_secret_keys: Vec::new(),
            allowed_destinations: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Error)]
pub enum PrivacyProblem {
    #[error(
        "privacy.entropy_min_length is {value}, it must be between {MIN_ENTROPY_LENGTH} and {MAX_ENTROPY_LENGTH}"
    )]
    EntropyLength { value: usize },
    #[error(
        "privacy.entropy_threshold is {value}, it must be a number between {MIN_ENTROPY_THRESHOLD} and {MAX_ENTROPY_THRESHOLD}"
    )]
    EntropyThreshold { value: f64 },
    #[error("privacy.extra_secret_keys lists {count} names, the limit is {MAX_EXTRA_KEYS}")]
    TooManyKeys { count: usize },
    #[error(
        "privacy.extra_secret_keys[{index}] is not a usable key name: use 2 to {MAX_KEY_LENGTH} letters, digits, dots, dashes, underscores or spaces"
    )]
    SecretKey { index: usize },
    #[error("privacy.allowed_destinations lists {count} entries, the limit is {MAX_DESTINATIONS}")]
    TooManyDestinations { count: usize },
    #[error("privacy.allowed_destinations[{index}]: {source}")]
    Destination { index: usize, source: DestinationError },
}

fn usable_key(key: &str) -> bool {
    let length = key.chars().count();
    (2..=MAX_KEY_LENGTH).contains(&length)
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b' '))
        && key.bytes().any(|byte| byte.is_ascii_alphanumeric())
}

impl PrivacySettings {
    pub fn validate(&self) -> Result<(), PrivacyProblem> {
        if !(MIN_ENTROPY_LENGTH..=MAX_ENTROPY_LENGTH).contains(&self.entropy_min_length) {
            return Err(PrivacyProblem::EntropyLength { value: self.entropy_min_length });
        }
        if !self.entropy_threshold.is_finite()
            || !(MIN_ENTROPY_THRESHOLD..=MAX_ENTROPY_THRESHOLD).contains(&self.entropy_threshold)
        {
            return Err(PrivacyProblem::EntropyThreshold { value: self.entropy_threshold });
        }
        if self.extra_secret_keys.len() > MAX_EXTRA_KEYS {
            return Err(PrivacyProblem::TooManyKeys { count: self.extra_secret_keys.len() });
        }
        if let Some(index) = self.extra_secret_keys.iter().position(|key| !usable_key(key)) {
            return Err(PrivacyProblem::SecretKey { index });
        }
        self.egress().map(|_| ())
    }

    pub fn egress(&self) -> Result<EgressPolicy, PrivacyProblem> {
        if self.allowed_destinations.len() > MAX_DESTINATIONS {
            return Err(PrivacyProblem::TooManyDestinations {
                count: self.allowed_destinations.len(),
            });
        }
        let mut rules = Vec::with_capacity(self.allowed_destinations.len());
        for (index, text) in self.allowed_destinations.iter().enumerate() {
            let rule: Rule =
                text.parse().map_err(|source| PrivacyProblem::Destination { index, source })?;
            rules.push(rule);
        }
        Ok(EgressPolicy::new(self.external_upload, rules))
    }
}

#[cfg(test)]
mod tests {
    use super::{PrivacyProblem, PrivacySettings};

    #[test]
    fn the_defaults_are_safe_and_valid() {
        let settings = PrivacySettings::default();
        assert!(!settings.external_upload);
        assert!(settings.redact_secrets);
        assert!(!settings.mask_ip_addresses);
        assert!(!settings.mask_emails);
        assert!(settings.validate().is_ok());
    }

    #[test]
    fn an_empty_table_equals_the_defaults() {
        let parsed: PrivacySettings = toml::from_str("").unwrap();
        assert_eq!(parsed, PrivacySettings::default());
    }

    #[test]
    fn unknown_keys_are_rejected() {
        let error = toml::from_str::<PrivacySettings>("upload = true").unwrap_err().to_string();
        assert!(error.contains("unknown field"), "{error}");
    }

    #[test]
    fn a_full_table_parses() {
        let parsed: PrivacySettings = toml::from_str(
            r#"
external_upload = true
redact_secrets = false
mask_ip_addresses = true
mask_emails = true
high_entropy = false
entropy_min_length = 32
entropy_threshold = 4.5
extra_secret_keys = ["x-internal-key"]
allowed_destinations = ["hub.example.com", "192.0.2.0/24"]
"#,
        )
        .unwrap();
        assert!(parsed.external_upload);
        assert_eq!(parsed.entropy_min_length, 32);
        assert_eq!(parsed.allowed_destinations.len(), 2);
        assert!(parsed.validate().is_ok());
    }

    #[test]
    fn entropy_bounds_are_enforced() {
        for value in [0, 15, 257] {
            let settings =
                PrivacySettings { entropy_min_length: value, ..PrivacySettings::default() };
            assert_eq!(settings.validate(), Err(PrivacyProblem::EntropyLength { value }));
        }
        for value in [1.9, 6.1, f64::NAN, f64::INFINITY, -1.0] {
            let settings =
                PrivacySettings { entropy_threshold: value, ..PrivacySettings::default() };
            assert!(
                matches!(settings.validate(), Err(PrivacyProblem::EntropyThreshold { .. })),
                "{value}"
            );
        }
    }

    #[test]
    fn the_shortest_entropy_length_is_longer_than_any_mask_word() {
        let longest_word = crate::Kind::ALL.iter().map(|kind| kind.name().len()).max().unwrap_or(0);
        assert!(super::MIN_ENTROPY_LENGTH > longest_word);
    }

    #[test]
    fn extra_key_names_are_checked() {
        for bad in ["", "a", "x=y", "key\n", "€€", "--", &"k".repeat(65)] {
            let settings = PrivacySettings {
                extra_secret_keys: vec![bad.to_owned()],
                ..PrivacySettings::default()
            };
            assert_eq!(settings.validate(), Err(PrivacyProblem::SecretKey { index: 0 }), "{bad:?}");
        }
        let many = PrivacySettings {
            extra_secret_keys: vec!["ab".to_owned(); 65],
            ..PrivacySettings::default()
        };
        assert_eq!(many.validate(), Err(PrivacyProblem::TooManyKeys { count: 65 }));
    }

    #[test]
    fn destinations_are_checked_and_the_error_names_the_entry() {
        let settings = PrivacySettings {
            allowed_destinations: vec!["hub.example.com".to_owned(), "not a host".to_owned()],
            ..PrivacySettings::default()
        };
        let error = settings.validate().unwrap_err();
        assert!(matches!(error, PrivacyProblem::Destination { index: 1, .. }));
        assert!(error.to_string().starts_with("privacy.allowed_destinations[1]"));
        let many = PrivacySettings {
            allowed_destinations: vec!["a.example.com".to_owned(); 257],
            ..PrivacySettings::default()
        };
        assert_eq!(many.validate(), Err(PrivacyProblem::TooManyDestinations { count: 257 }));
    }

    #[test]
    fn the_policy_follows_the_settings() {
        let settings = PrivacySettings {
            allowed_destinations: vec!["hub.example.com".to_owned()],
            ..PrivacySettings::default()
        };
        let policy = settings.egress().unwrap();
        assert!(!policy.external_upload());
        assert_eq!(policy.rules().len(), 1);
    }
}
