use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::key::{KeyError, PublicKey};
use crate::keyring::{Keyring, PROJECT_KEYS};

pub const MAX_KEYS: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum TrustProblem {
    #[error("trust.keys lists {count} keys, the limit is {MAX_KEYS}")]
    TooManyKeys { count: usize },
    #[error("trust.keys[{index}]: {source}")]
    Key { index: usize, source: KeyError },
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TrustSettings {
    pub keys: Vec<String>,
    pub require_signed_models: bool,
}

impl TrustSettings {
    pub fn validate(&self) -> Result<(), TrustProblem> {
        self.parse().map(|_| ())
    }

    fn parse(&self) -> Result<Vec<PublicKey>, TrustProblem> {
        if self.keys.len() > MAX_KEYS {
            return Err(TrustProblem::TooManyKeys { count: self.keys.len() });
        }
        self.keys
            .iter()
            .enumerate()
            .map(|(index, text)| {
                PublicKey::parse(text).map_err(|source| TrustProblem::Key { index, source })
            })
            .collect()
    }

    pub fn keyring(&self) -> Result<Keyring, TrustProblem> {
        let mut keys: Vec<PublicKey> =
            PROJECT_KEYS.iter().filter_map(|text| PublicKey::parse(text).ok()).collect();
        keys.extend(self.parse()?);
        Ok(Keyring::new(keys))
    }
}

#[cfg(test)]
mod tests {
    use super::{TrustProblem, TrustSettings};
    use crate::PROJECT_KEYS;

    const KEY: &str = "ed25519:d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";

    #[test]
    fn the_defaults_trust_only_the_project_keys_and_do_not_require_signatures() {
        let settings: TrustSettings = toml::from_str("").unwrap();
        assert_eq!(settings, TrustSettings::default());
        assert!(!settings.require_signed_models);
        let keyring = settings.keyring().unwrap();
        assert_eq!(keyring.keys().len(), PROJECT_KEYS.len());
        assert!(!keyring.is_empty());
    }

    #[test]
    fn keys_are_parsed_checked_and_bounded() {
        let settings = TrustSettings { keys: vec![KEY.to_owned()], require_signed_models: true };
        assert_eq!(settings.keyring().unwrap().keys().len(), PROJECT_KEYS.len() + 1);
        let bad = TrustSettings {
            keys: vec![KEY.to_owned(), "nope".to_owned()],
            ..TrustSettings::default()
        };
        assert!(matches!(bad.validate(), Err(TrustProblem::Key { index: 1, .. })));
        let many = TrustSettings { keys: vec![KEY.to_owned(); 17], ..TrustSettings::default() };
        assert_eq!(many.validate(), Err(TrustProblem::TooManyKeys { count: 17 }));
    }

    #[test]
    fn unknown_keys_are_rejected() {
        assert!(toml::from_str::<TrustSettings>("roots = []").is_err());
    }
}
