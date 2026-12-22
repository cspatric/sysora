use std::collections::BTreeMap;

use serde::Deserialize;
use sysora_cognition::Mechanism;

use crate::error::ReasonerError;

pub const BUILTIN: &str = include_str!("../../eval/answer-key.toml");
pub const KEY_SCHEMA: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyEntry {
    pub lab: String,
    #[serde(default)]
    pub accept: Vec<Mechanism>,
    pub observable: bool,
    pub basis: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyFile {
    schema: u32,
    #[serde(default)]
    fault: Vec<KeyEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnswerKey {
    entries: BTreeMap<String, KeyEntry>,
}

impl AnswerKey {
    pub fn builtin() -> Result<Self, ReasonerError> {
        Self::parse(BUILTIN)
    }

    pub fn parse(text: &str) -> Result<Self, ReasonerError> {
        let file: KeyFile = toml::from_str(text)
            .map_err(|error| ReasonerError::Evaluation(format!("the answer key: {error}")))?;
        if file.schema != KEY_SCHEMA {
            return Err(ReasonerError::Evaluation(format!(
                "the answer key has schema {} and this build reads schema {KEY_SCHEMA}",
                file.schema
            )));
        }
        let mut entries = BTreeMap::new();
        for entry in file.fault {
            if entry.accept.contains(&Mechanism::Undetermined) {
                return Err(ReasonerError::Evaluation(format!(
                    "the answer key accepts `undetermined` for {}: leave `accept` empty instead",
                    entry.lab
                )));
            }
            if !entry.accept.is_empty() && entry.basis.trim().is_empty() {
                return Err(ReasonerError::Evaluation(format!(
                    "the answer key gives no basis for {}",
                    entry.lab
                )));
            }
            if entries.insert(entry.lab.clone(), entry.clone()).is_some() {
                return Err(ReasonerError::Evaluation(format!(
                    "the answer key lists {} twice",
                    entry.lab
                )));
            }
        }
        Ok(Self { entries })
    }

    pub fn get(&self, lab: &str) -> Option<&KeyEntry> {
        self.entries.get(lab)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use sysora_cognition::Mechanism;

    use super::AnswerKey;

    #[test]
    fn the_built_in_key_parses_and_names_known_mechanisms_only() {
        let key = AnswerKey::builtin().unwrap();
        assert!(key.len() >= 20);
        let cpu = key.get("cpu_saturation").unwrap();
        assert_eq!(cpu.accept, [Mechanism::CpuRunQueueSaturation]);
        assert!(cpu.observable);
        assert_eq!(key.get("network_delay").unwrap().accept.len(), 0);
        assert!(!key.get("cpu_throttling").unwrap().observable);
    }

    #[test]
    fn a_key_with_an_unknown_mechanism_a_repeat_or_another_schema_is_refused() {
        let unknown = "schema = 1\n[[fault]]\nlab = \"a\"\naccept = [\"nonsense\"]\nobservable = true\nbasis = \"b\"\n";
        assert!(AnswerKey::parse(unknown).is_err());
        let twice = "schema = 1\n[[fault]]\nlab = \"a\"\nobservable = true\nbasis = \"b\"\n[[fault]]\nlab = \"a\"\nobservable = true\nbasis = \"b\"\n";
        assert!(AnswerKey::parse(twice).is_err());
        assert!(AnswerKey::parse("schema = 2\n").is_err());
        let extra =
            "schema = 1\n[[fault]]\nlab = \"a\"\nobservable = true\nbasis = \"b\"\nnote = \"x\"\n";
        assert!(AnswerKey::parse(extra).is_err());
    }

    #[test]
    fn undetermined_is_never_an_accepted_answer_and_a_basis_is_needed() {
        let undetermined = "schema = 1\n[[fault]]\nlab = \"a\"\naccept = [\"undetermined\"]\nobservable = true\nbasis = \"b\"\n";
        assert!(AnswerKey::parse(undetermined).is_err());
        let no_basis = "schema = 1\n[[fault]]\nlab = \"a\"\naccept = [\"cpu_throttling\"]\nobservable = true\nbasis = \" \"\n";
        assert!(AnswerKey::parse(no_basis).is_err());
    }
}
