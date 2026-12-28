use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::digest::{sha256_file_hex, sha256_hex};
use crate::manifest::SCHEMA;
use crate::manifest2::{ManifestV2, SCHEMA_V2};
use crate::{
    Architecture, Manifest, MemoryBudget, Mode, Model, ModelEntry, Network, PackError, Tier,
};

pub const MANIFEST_FILE: &str = "manifest.toml";

const HEADER_ALLOWANCE: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rejection {
    #[error("the weight file is missing")]
    Missing,
    #[error("the weight file cannot be read: {0}")]
    Unreadable(String),
    #[error("the digest does not match: expected {expected}, found {actual}")]
    HashMismatch { expected: String, actual: String },
    #[error("architecture {0:?} is not supported by this build")]
    UnsupportedArchitecture(String),
    #[error("the weights are invalid: {0}")]
    InvalidWeights(String),
    #[error("the network takes {actual} inputs but the manifest describes {expected}")]
    InputMismatch { expected: usize, actual: usize },
    #[error("the network produces {0} outputs but a score needs exactly one")]
    OutputMismatch(usize),
    #[error("the network produces {actual} outputs but the manifest names {expected}")]
    OutputCount { expected: usize, actual: usize },
    #[error("the features do not form the channel by step layout the network reads")]
    SequenceLayout,
    #[error("it needs {needed} bytes but only {remaining} remain in the memory budget")]
    OverBudget { needed: usize, remaining: usize },
    #[error(
        "it was trained on readings {expected_ms} ms apart but the agent samples every {actual_ms} ms"
    )]
    IntervalMismatch { expected_ms: u64, actual_ms: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verification {
    pub id: String,
    pub failure: Option<Rejection>,
}

impl Verification {
    pub fn is_verified(&self) -> bool {
        self.failure.is_none()
    }
}

#[derive(Debug)]
pub struct LoadedModel {
    pub entry: ModelEntry,
    pub network: Network,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelSummary {
    pub id: String,
    pub tier: Tier,
    pub domain: String,
    pub parameters: usize,
    pub memory_bytes: usize,
    #[serde(default)]
    pub architecture: String,
    #[serde(default)]
    pub mode: Mode,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub outputs: Vec<String>,
}

impl LoadedModel {
    pub fn summary(&self) -> ModelSummary {
        ModelSummary {
            id: self.entry.id.clone(),
            tier: self.entry.tier,
            domain: self.entry.domain.clone(),
            parameters: self.network.parameter_count(),
            memory_bytes: self.network.memory_bytes(),
            architecture: self.network.architecture().to_string(),
            mode: self.entry.mode,
            version: self.entry.version.clone(),
            outputs: self.entry.outputs.iter().map(|output| output.name.clone()).collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RejectedModel {
    pub id: String,
    pub reason: Rejection,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoadSummary {
    pub loaded: Vec<ModelSummary>,
    pub rejected: Vec<RejectedModel>,
    pub used_bytes: usize,
    pub budget_bytes: usize,
}

#[derive(Debug, Default)]
pub struct LoadReport {
    pub loaded: Vec<LoadedModel>,
    pub rejected: Vec<RejectedModel>,
    pub used_bytes: usize,
    pub budget_bytes: usize,
}

impl LoadReport {
    pub fn summary(&self) -> LoadSummary {
        LoadSummary {
            loaded: self.loaded.iter().map(LoadedModel::summary).collect(),
            rejected: self.rejected.clone(),
            used_bytes: self.used_bytes,
            budget_bytes: self.budget_bytes,
        }
    }
}

#[derive(Debug)]
pub struct ModelPack {
    root: PathBuf,
    manifest: Manifest,
}

#[derive(Deserialize)]
struct SchemaProbe {
    schema: u32,
}

impl PackError {
    pub fn is_missing(&self) -> bool {
        matches!(self, Self::Read { source, .. } if source.kind() == io::ErrorKind::NotFound)
    }
}

impl ModelPack {
    pub fn open(root: impl AsRef<Path>) -> Result<Self, PackError> {
        let root = root.as_ref().to_path_buf();
        let path = root.join(MANIFEST_FILE);
        let text = fs::read_to_string(&path)
            .map_err(|source| PackError::Read { path: path.clone(), source })?;
        let probe: SchemaProbe = toml::from_str(&text)
            .map_err(|source| PackError::Parse { path: path.clone(), source })?;
        let manifest = match probe.schema {
            SCHEMA => Manifest::parse(&text).map_err(|source| PackError::Parse { path, source })?,
            SCHEMA_V2 => ManifestV2::parse(&text)
                .map_err(|source| PackError::Parse { path, source })?
                .into_manifest()?,
            found => return Err(PackError::UnsupportedSchema { found, supported: SCHEMA_V2 }),
        };
        manifest.validate()?;
        Ok(Self { root, manifest })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn verify(&self) -> Vec<Verification> {
        self.manifest
            .models
            .iter()
            .map(|entry| Verification { id: entry.id.clone(), failure: self.check(entry).err() })
            .collect()
    }

    pub fn load(&self, budget: MemoryBudget) -> LoadReport {
        self.load_checked(budget, None)
    }

    pub fn load_at(&self, budget: MemoryBudget, interval: Duration) -> LoadReport {
        self.load_checked(budget, Some(interval))
    }

    fn load_checked(&self, budget: MemoryBudget, interval: Option<Duration>) -> LoadReport {
        let mut report = LoadReport { budget_bytes: budget.bytes(), ..LoadReport::default() };
        for entry in &self.manifest.models {
            match self.load_entry(entry, interval, budget.remaining_after(report.used_bytes)) {
                Ok(network) => {
                    report.used_bytes = report.used_bytes.saturating_add(network.memory_bytes());
                    report.loaded.push(LoadedModel { entry: entry.clone(), network });
                }
                Err(reason) => report.rejected.push(RejectedModel { id: entry.id.clone(), reason }),
            }
        }
        report
    }

    fn check(&self, entry: &ModelEntry) -> Result<(), Rejection> {
        let actual = sha256_file_hex(&self.root.join(&entry.file))
            .map_err(|error| read_rejection(&error))?;
        digest_matches(entry, &actual)
    }

    fn load_entry(
        &self,
        entry: &ModelEntry,
        interval: Option<Duration>,
        remaining: usize,
    ) -> Result<Network, Rejection> {
        let architecture: Architecture = entry
            .architecture
            .parse()
            .map_err(|name: String| Rejection::UnsupportedArchitecture(name))?;
        check_interval(entry, interval)?;
        let path = self.root.join(&entry.file);
        let size = fs::metadata(&path).map_err(|error| read_rejection(&error))?.len();
        let size = usize::try_from(size).unwrap_or(usize::MAX);
        if size > remaining.saturating_add(HEADER_ALLOWANCE) {
            return Err(Rejection::OverBudget { needed: size, remaining });
        }
        let bytes = fs::read(&path).map_err(|error| read_rejection(&error))?;
        digest_matches(entry, &sha256_hex(&bytes))?;
        let features = entry
            .feature_set()
            .map_err(|problem| Rejection::InvalidWeights(problem.to_string()))?;
        let expected = features.output_len();
        let network = Network::from_safetensors(
            architecture,
            &bytes,
            &entry.activations,
            entry.precision,
            expected,
        )
        .map_err(|error| Rejection::InvalidWeights(error.to_string()))?;
        if network.input_len() != expected {
            return Err(Rejection::InputMismatch { expected, actual: network.input_len() });
        }
        if let Some(channels) = network.channels()
            && features.sequence_shape().map(|(count, _)| count) != Some(channels)
        {
            return Err(Rejection::SequenceLayout);
        }
        if entry.outputs.is_empty() {
            if network.output_len() != 1 {
                return Err(Rejection::OutputMismatch(network.output_len()));
            }
        } else if network.output_len() != entry.outputs.len() {
            return Err(Rejection::OutputCount {
                expected: entry.outputs.len(),
                actual: network.output_len(),
            });
        }
        let needed = network.memory_bytes();
        if needed > remaining {
            return Err(Rejection::OverBudget { needed, remaining });
        }
        Ok(network)
    }
}

fn check_interval(entry: &ModelEntry, interval: Option<Duration>) -> Result<(), Rejection> {
    let (Some(expected_ms), Some(interval)) = (entry.input.interval_ms, interval) else {
        return Ok(());
    };
    let actual_ms = interval.as_millis();
    if u128::from(expected_ms) == actual_ms {
        return Ok(());
    }
    Err(Rejection::IntervalMismatch {
        expected_ms,
        actual_ms: u64::try_from(actual_ms).unwrap_or(u64::MAX),
    })
}

fn digest_matches(entry: &ModelEntry, actual: &str) -> Result<(), Rejection> {
    if entry.sha256.eq_ignore_ascii_case(actual) {
        return Ok(());
    }
    Err(Rejection::HashMismatch {
        expected: entry.sha256.to_ascii_lowercase(),
        actual: actual.to_owned(),
    })
}

fn read_rejection(error: &io::Error) -> Rejection {
    if error.kind() == io::ErrorKind::NotFound {
        Rejection::Missing
    } else {
        Rejection::Unreadable(error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use super::{ModelPack, RejectedModel, Rejection};
    use crate::testing::pack::{Spec, demo_weights, write_pack};
    use crate::testing::safetensors_bytes;
    use crate::{MemoryBudget, Model, ModelError, PackError, Tier};

    fn open(specs: &[Spec<'_>]) -> (tempfile::TempDir, ModelPack) {
        let directory = tempfile::tempdir().unwrap();
        write_pack(directory.path(), 1, specs);
        let pack = ModelPack::open(directory.path()).unwrap();
        (directory, pack)
    }

    fn paced(id: &'static str, file: &'static str, interval_ms: u64) -> Spec<'static> {
        Spec { interval_ms: Some(interval_ms), ..Spec::valid(id, file) }
    }

    #[test]
    fn a_model_trained_at_another_interval_is_rejected_with_both_intervals() {
        let (_directory, pack) = open(&[paced("nano-memory", "memory.safetensors", 1_000)]);
        let report = pack.load_at(MemoryBudget::from_megabytes(1), Duration::from_secs(10));
        assert!(report.loaded.is_empty());
        assert_eq!(
            report.rejected,
            vec![RejectedModel {
                id: "nano-memory".to_owned(),
                reason: Rejection::IntervalMismatch { expected_ms: 1_000, actual_ms: 10_000 },
            }]
        );
        assert_eq!(report.used_bytes, 0);
    }

    #[test]
    fn a_model_trained_at_the_same_interval_loads() {
        let (_directory, pack) = open(&[paced("nano-memory", "memory.safetensors", 10_000)]);
        let report = pack.load_at(MemoryBudget::from_megabytes(1), Duration::from_secs(10));
        assert_eq!(report.rejected, Vec::new());
        assert_eq!(report.loaded.len(), 1);
    }

    #[test]
    fn an_interval_that_differs_by_a_millisecond_is_rejected() {
        let (_directory, pack) = open(&[paced("nano-memory", "memory.safetensors", 10_000)]);
        let report = pack.load_at(MemoryBudget::from_megabytes(1), Duration::from_millis(10_001));
        assert_eq!(report.loaded.len(), 0);
        assert_eq!(report.rejected.len(), 1);
    }

    #[test]
    fn a_model_without_an_interval_loads_at_any_interval() {
        let (_directory, pack) = open(&[Spec::valid("nano-memory", "memory.safetensors")]);
        let report = pack.load_at(MemoryBudget::from_megabytes(1), Duration::from_secs(3));
        assert_eq!(report.rejected, Vec::new());
        assert_eq!(report.loaded.len(), 1);
    }

    #[test]
    fn loading_without_an_interval_to_compare_skips_the_check() {
        let (_directory, pack) = open(&[paced("nano-memory", "memory.safetensors", 1_000)]);
        let report = pack.load(MemoryBudget::from_megabytes(1));
        assert_eq!(report.rejected, Vec::new());
        assert_eq!(report.loaded.len(), 1);
    }

    #[test]
    fn a_mismatched_model_does_not_use_the_budget_of_the_ones_that_load() {
        let (_directory, pack) = open(&[
            paced("nano-memory", "memory.safetensors", 1_000),
            paced("nano-cpu", "cpu.safetensors", 10_000),
        ]);
        let report = pack.load_at(MemoryBudget::from_megabytes(1), Duration::from_secs(10));
        assert_eq!(report.loaded.len(), 1);
        assert_eq!(report.loaded[0].entry.id, "nano-cpu");
        assert_eq!(report.rejected.len(), 1);
        assert_eq!(report.used_bytes, report.loaded[0].network.memory_bytes());
    }

    #[test]
    fn a_manifest_with_a_zero_interval_is_invalid() {
        let directory = tempfile::tempdir().unwrap();
        write_pack(directory.path(), 1, &[paced("nano-memory", "memory.safetensors", 0)]);
        assert!(matches!(ModelPack::open(directory.path()), Err(PackError::Invalid(_))));
    }

    #[test]
    fn loads_every_verified_model_within_the_budget() {
        let (_directory, pack) = open(&[
            Spec::valid("nano-memory", "memory.safetensors"),
            Spec::valid("nano-cpu", "cpu.safetensors"),
        ]);
        let report = pack.load(MemoryBudget::from_megabytes(1));
        assert_eq!(report.rejected, Vec::new());
        assert_eq!(report.loaded.len(), 2);
        let expected: usize = report.loaded.iter().map(|model| model.network.memory_bytes()).sum();
        assert_eq!(report.used_bytes, expected);
        assert_eq!(report.budget_bytes, 1024 * 1024);
        let model = &report.loaded[0];
        assert_eq!(model.entry.tier, Tier::Nano);
        let output = model.network.predict(&[0.1, 0.2, 0.3, 0.4]).unwrap();
        assert_eq!(output.len(), 1);
        assert!((0.0..=1.0).contains(&output[0]));
    }

    #[test]
    fn a_tampered_file_is_rejected_with_both_digests() {
        let mut tampered = Spec::valid("nano-memory", "memory.safetensors");
        tampered.digest = Some("0".repeat(64));
        let (_directory, pack) = open(&[tampered, Spec::valid("nano-cpu", "cpu.safetensors")]);
        let report = pack.load(MemoryBudget::from_megabytes(1));
        assert_eq!(report.loaded.len(), 1);
        assert_eq!(report.loaded[0].entry.id, "nano-cpu");
        assert!(matches!(
            report.rejected[0].reason,
            Rejection::HashMismatch { ref expected, .. } if *expected == "0".repeat(64)
        ));
    }

    #[test]
    fn a_missing_file_is_reported_as_missing() {
        let (directory, pack) = open(&[Spec::valid("nano-memory", "memory.safetensors")]);
        fs::remove_file(directory.path().join("memory.safetensors")).unwrap();
        let report = pack.load(MemoryBudget::from_megabytes(1));
        assert_eq!(report.rejected[0].reason, Rejection::Missing);
        assert_eq!(pack.verify()[0].failure, Some(Rejection::Missing));
    }

    #[test]
    fn unsupported_architectures_are_skipped_without_reading_the_file() {
        let mut spec = Spec::valid("future", "future.safetensors");
        spec.architecture = "transformer";
        let (_directory, pack) = open(&[spec]);
        let report = pack.load(MemoryBudget::from_megabytes(1));
        assert_eq!(
            report.rejected[0].reason,
            Rejection::UnsupportedArchitecture("transformer".to_owned())
        );
    }

    #[test]
    fn the_budget_is_spent_in_manifest_order() {
        let (_directory, pack) = open(&[
            Spec::valid("first", "first.safetensors"),
            Spec::valid("second", "second.safetensors"),
        ]);
        let one_model = pack.load(MemoryBudget::from_megabytes(1)).loaded[0].network.memory_bytes();
        let report = pack.load(MemoryBudget::from_bytes(one_model + 8));
        assert_eq!(report.loaded.len(), 1);
        assert_eq!(report.loaded[0].entry.id, "first");
        assert!(matches!(report.rejected[0].reason, Rejection::OverBudget { .. }));
        assert_eq!(report.rejected[0].id, "second");
    }

    #[test]
    fn an_oversized_file_is_refused_before_it_is_read() {
        let mut huge = Spec::valid("huge", "huge.safetensors");
        huge.bytes = vec![0_u8; 2 * 1024 * 1024];
        let (_directory, pack) = open(&[huge]);
        let report = pack.load(MemoryBudget::from_bytes(4096));
        assert!(matches!(
            report.rejected[0].reason,
            Rejection::OverBudget { needed, remaining: 4096 } if needed >= 2 * 1024 * 1024
        ));
    }

    #[test]
    fn the_early_refusal_allows_64_kib_for_the_header() {
        let limit = 4096 + 64 * 1024;
        let mut at_the_limit = Spec::valid("at-the-limit", "at.safetensors");
        at_the_limit.bytes = vec![0_u8; limit];
        let mut over_the_limit = Spec::valid("over-the-limit", "over.safetensors");
        over_the_limit.bytes = vec![0_u8; limit + 1];
        let (_directory, pack) = open(&[at_the_limit, over_the_limit]);
        let report = pack.load(MemoryBudget::from_bytes(4096));
        assert!(matches!(report.rejected[0].reason, Rejection::InvalidWeights(_)));
        assert_eq!(
            report.rejected[1].reason,
            Rejection::OverBudget { needed: limit + 1, remaining: 4096 }
        );
    }

    #[test]
    fn a_network_that_disagrees_with_the_manifest_is_rejected() {
        let mut wrong_window = Spec::valid("wrong-window", "window.safetensors");
        wrong_window.window = 3;
        let mut two_outputs = Spec::valid("two-outputs", "outputs.safetensors");
        two_outputs.bytes = safetensors_bytes(&[
            ("layers.0.weight", vec![3, 4], vec![0.1; 12]),
            ("layers.0.bias", vec![3], vec![0.0; 3]),
            ("layers.1.weight", vec![2, 3], vec![0.1; 6]),
            ("layers.1.bias", vec![2], vec![0.0; 2]),
        ]);
        let mut garbage = Spec::valid("garbage", "garbage.safetensors");
        garbage.bytes = b"definitely not safetensors".to_vec();
        let (_directory, pack) = open(&[wrong_window, two_outputs, garbage]);
        let report = pack.load(MemoryBudget::from_megabytes(1));
        assert_eq!(report.loaded.len(), 0);
        assert_eq!(report.rejected[0].reason, Rejection::InputMismatch { expected: 6, actual: 4 });
        assert_eq!(report.rejected[1].reason, Rejection::OutputMismatch(2));
        assert!(matches!(report.rejected[2].reason, Rejection::InvalidWeights(_)));
    }

    #[test]
    fn verification_reports_each_model_without_loading_it() {
        let mut tampered = Spec::valid("bad", "bad.safetensors");
        tampered.digest = Some("f".repeat(64));
        let (_directory, pack) = open(&[Spec::valid("good", "good.safetensors"), tampered]);
        let results = pack.verify();
        assert!(results[0].is_verified());
        assert!(!results[1].is_verified());
        assert_eq!(results[1].id, "bad");
    }

    #[test]
    fn opening_reports_a_missing_manifest_distinctly() {
        let directory = tempfile::tempdir().unwrap();
        let error = ModelPack::open(directory.path()).unwrap_err();
        assert!(error.is_missing());
    }

    #[test]
    fn opening_rejects_unreadable_and_incompatible_manifests() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join("manifest.toml"), "this is = not [valid").unwrap();
        assert!(matches!(ModelPack::open(directory.path()), Err(PackError::Parse { .. })));

        fs::write(directory.path().join("manifest.toml"), "schema = 99\nnew_thing = true\n")
            .unwrap();
        assert!(matches!(
            ModelPack::open(directory.path()),
            Err(PackError::UnsupportedSchema { found: 99, supported: 2 })
        ));
    }

    #[test]
    fn opening_rejects_manifests_that_escape_the_pack_directory() {
        let directory = tempfile::tempdir().unwrap();
        let spec = Spec::valid("escape", "../outside.safetensors");
        write_pack(directory.path(), 1, &[spec]);
        assert!(matches!(ModelPack::open(directory.path()), Err(PackError::Invalid(_))));
    }

    #[test]
    fn predictions_reject_malformed_inputs_after_loading() {
        let (_directory, pack) = open(&[Spec::valid("nano", "nano.safetensors")]);
        let report = pack.load(MemoryBudget::from_megabytes(1));
        let network = &report.loaded[0].network;
        assert_eq!(
            network.predict(&[0.0; 3]).unwrap_err(),
            ModelError::InputLength { expected: 4, actual: 3 }
        );
        assert_eq!(
            demo_weights(4).len(),
            fs::read(pack.root().join("nano.safetensors")).unwrap().len()
        );
    }

    #[test]
    fn the_summary_lists_loaded_and_rejected_models() {
        let mut tampered = Spec::valid("bad", "bad.safetensors");
        tampered.digest = Some("e".repeat(64));
        let (_directory, pack) = open(&[Spec::valid("good", "good.safetensors"), tampered]);
        let summary = pack.load(MemoryBudget::from_megabytes(1)).summary();
        assert_eq!(summary.loaded.len(), 1);
        assert_eq!(summary.loaded[0].id, "good");
        assert_eq!(summary.loaded[0].parameters, 12 + 3 + 3 + 1);
        assert_eq!(summary.rejected[0].id, "bad");
    }
}
