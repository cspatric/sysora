use std::collections::BTreeSet;
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};

use crate::features::FeatureSet;
use crate::{Activation, InputSpec, ManifestProblem, Mode, OutputSpec, Precision, Thresholds};

pub const SCHEMA: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Nano,
    Predictor,
    Embedding,
    Verifier,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelEntry {
    pub id: String,
    pub tier: Tier,
    pub domain: String,
    pub file: String,
    pub sha256: String,
    pub architecture: String,
    pub activations: Vec<Activation>,
    pub license: String,
    #[serde(default)]
    pub source: Option<String>,
    pub input: InputSpec,
    pub thresholds: Thresholds,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub mode: Mode,
    #[serde(default)]
    pub precision: Precision,
    #[serde(default)]
    pub card: Option<String>,
    #[serde(default)]
    pub outputs: Vec<OutputSpec>,
    #[serde(default)]
    pub spec: Option<SpecRef>,
    #[serde(skip)]
    pub features: Option<FeatureSet>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecRef {
    pub id: String,
    pub version: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub schema: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default, rename = "model")]
    pub models: Vec<ModelEntry>,
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(text)
    }

    pub fn validate(&self) -> Result<(), ManifestProblem> {
        let mut seen = BTreeSet::new();
        for entry in &self.models {
            entry.validate()?;
            if !seen.insert(entry.id.as_str()) {
                return Err(ManifestProblem::DuplicateId { id: entry.id.clone() });
            }
        }
        Ok(())
    }

    pub fn entry(&self, id: &str) -> Option<&ModelEntry> {
        self.models.iter().find(|entry| entry.id == id)
    }
}

impl ModelEntry {
    pub fn feature_set(&self) -> Result<FeatureSet, crate::FeatureProblem> {
        match &self.features {
            Some(set) => Ok(set.clone()),
            None => FeatureSet::from_input_spec(&self.input),
        }
    }

    fn validate(&self) -> Result<(), ManifestProblem> {
        if self.id.trim().is_empty() {
            return Err(ManifestProblem::EmptyId);
        }
        if !is_plain_file_name(&self.file) {
            return Err(ManifestProblem::UnsafeFileName {
                id: self.id.clone(),
                file: self.file.clone(),
            });
        }
        if !is_sha256_hex(&self.sha256) {
            return Err(ManifestProblem::MalformedDigest { id: self.id.clone() });
        }
        if self.features.is_some() {
            return self.validate_outputs();
        }
        self.input
            .validate()
            .map_err(|problem| ManifestProblem::Input { id: self.id.clone(), problem })?;
        if !self.thresholds.is_valid() {
            return Err(ManifestProblem::Thresholds { id: self.id.clone() });
        }
        Ok(())
    }

    fn validate_outputs(&self) -> Result<(), ManifestProblem> {
        let id = || self.id.clone();
        if self.input.interval_ms == Some(0) {
            return Err(ManifestProblem::Input {
                id: id(),
                problem: crate::InputProblem::ZeroInterval,
            });
        }
        if let Some(card) = &self.card
            && !is_plain_file_name(card)
        {
            return Err(ManifestProblem::UnsafeFileName { id: id(), file: card.clone() });
        }
        if self.outputs.is_empty() {
            return Err(ManifestProblem::NoOutputs { id: id() });
        }
        let mut seen = BTreeSet::new();
        for output in &self.outputs {
            if output.name.trim().is_empty() || !seen.insert(output.name.as_str()) {
                return Err(ManifestProblem::OutputName { id: id(), name: output.name.clone() });
            }
            if output.thresholds.is_some_and(|thresholds| !thresholds.is_valid()) {
                return Err(ManifestProblem::Thresholds { id: id() });
            }
            output.calibration.validate().map_err(|problem| ManifestProblem::Calibration {
                id: id(),
                output: output.name.clone(),
                problem,
            })?;
        }
        Ok(())
    }
}

fn is_plain_file_name(name: &str) -> bool {
    let mut components = Path::new(name).components();
    matches!((components.next(), components.next()), (Some(Component::Normal(_)), None))
        && !name.contains(['/', '\\'])
}

fn is_sha256_hex(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::{Manifest, SCHEMA, Tier};
    use crate::{Activation, InputProblem, ManifestProblem};

    pub(crate) const DIGEST: &str =
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn manifest_text(id: &str, file: &str, digest: &str, thresholds: &str) -> String {
        format!(
            r#"
schema = 1
name = "demo"
version = "0.1.0"

[[model]]
id = "{id}"
tier = "nano"
domain = "memory"
file = "{file}"
sha256 = "{digest}"
architecture = "mlp"
activations = ["relu", "sigmoid"]
license = "Apache-2.0"
source = "https://example.invalid/demo"
thresholds = {thresholds}

[model.input]
window = 4

[[model.input.features]]
series = "mem.used_percent"
mean = 50.0
std = 20.0

[[model.input.features]]
series = "pressure.some_avg10"
labels = {{ resource = "memory" }}
mean = 1.0
std = 3.0
"#
        )
    }

    fn parse(id: &str, file: &str, digest: &str, thresholds: &str) -> Manifest {
        Manifest::parse(&manifest_text(id, file, digest, thresholds)).unwrap()
    }

    const GOOD: &str = "{ warning = 0.6, critical = 0.9 }";

    #[test]
    fn parses_a_complete_manifest() {
        let manifest = parse("nano-memory", "nano-memory.safetensors", DIGEST, GOOD);
        assert_eq!(manifest.schema, SCHEMA);
        let entry = manifest.entry("nano-memory").unwrap();
        assert_eq!(entry.tier, Tier::Nano);
        assert_eq!(entry.activations, [Activation::Relu, Activation::Sigmoid]);
        assert_eq!(entry.input.input_len(), 8);
        assert_eq!(entry.input.features[1].labels["resource"], "memory");
        assert_eq!(entry.source.as_deref(), Some("https://example.invalid/demo"));
        assert!(manifest.validate().is_ok());
    }

    #[test]
    fn unknown_keys_do_not_break_older_readers() {
        let text = format!("{}\nfuture_field = 1\n", manifest_text("a", "a.bin", DIGEST, GOOD));
        assert!(Manifest::parse(&text).is_ok());
    }

    #[test]
    fn rejects_unsafe_file_names() {
        for file in ["../escape.bin", "/etc/passwd", "dir/model.bin", "..", "a\\b.bin", ""] {
            let mut manifest = parse("a", "a.bin", DIGEST, GOOD);
            manifest.models[0].file = file.to_owned();
            assert!(
                matches!(manifest.validate(), Err(ManifestProblem::UnsafeFileName { .. })),
                "{file:?} should be rejected"
            );
        }
    }

    #[test]
    fn rejects_malformed_digests() {
        for digest in ["", "abc", &"g".repeat(64), &"a".repeat(63)] {
            let manifest = parse("a", "a.bin", digest, GOOD);
            assert_eq!(
                manifest.validate().unwrap_err(),
                ManifestProblem::MalformedDigest { id: "a".to_owned() }
            );
        }
    }

    #[test]
    fn rejects_duplicate_and_empty_ids() {
        let mut manifest = parse("a", "a.bin", DIGEST, GOOD);
        manifest.models.push(manifest.models[0].clone());
        assert_eq!(
            manifest.validate().unwrap_err(),
            ManifestProblem::DuplicateId { id: "a".to_owned() }
        );
        let blank = parse(" ", "a.bin", DIGEST, GOOD);
        assert_eq!(blank.validate().unwrap_err(), ManifestProblem::EmptyId);
    }

    #[test]
    fn rejects_bad_thresholds_and_inputs() {
        let manifest = parse("a", "a.bin", DIGEST, "{ warning = 0.9, critical = 0.5 }");
        assert_eq!(
            manifest.validate().unwrap_err(),
            ManifestProblem::Thresholds { id: "a".to_owned() }
        );
        let mut manifest = parse("a", "a.bin", DIGEST, GOOD);
        manifest.models[0].input.window = 0;
        assert_eq!(
            manifest.validate().unwrap_err(),
            ManifestProblem::Input { id: "a".to_owned(), problem: InputProblem::EmptyWindow }
        );
    }

    #[test]
    fn serializes_and_parses_back_to_the_same_manifest() {
        let manifest = parse("a", "a.bin", DIGEST, GOOD);
        let text = toml::to_string(&manifest).unwrap();
        assert_eq!(Manifest::parse(&text).unwrap(), manifest);
    }
}
