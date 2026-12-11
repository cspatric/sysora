use std::fs;
use std::path::PathBuf;

use serde::Deserialize;
use sysora_models::{LoadedModel, MemoryBudget, ModelPack};

pub const MODEL_ID: &str = "nano-contract";

const TOLERANCE: f32 = 1e-5;

pub fn fixture_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ml/tests/fixtures/pack")
}

#[derive(Debug, Deserialize)]
pub struct Case {
    pub input: Vec<f32>,
    pub output: f32,
}

#[derive(Debug, Deserialize)]
pub struct Normalization {
    pub feature: usize,
    pub raw: f64,
    pub normalized: f32,
}

#[derive(Debug, Deserialize)]
pub struct Expected {
    pub model: String,
    #[serde(rename = "case")]
    pub cases: Vec<Case>,
    #[serde(rename = "normalization")]
    pub normalizations: Vec<Normalization>,
}

pub fn expected() -> Expected {
    let text = fs::read_to_string(fixture_root().join("expected.toml")).unwrap();
    toml::from_str(&text).unwrap()
}

pub fn loaded() -> LoadedModel {
    let report = ModelPack::open(fixture_root()).unwrap().load(MemoryBudget::from_megabytes(1));
    assert!(report.rejected.is_empty(), "rejected: {:?}", report.rejected);
    let mut models = report.loaded;
    assert_eq!(models.len(), 1);
    models.remove(0)
}

pub fn assert_close(actual: f32, expected: f32, context: &str) {
    assert!((actual - expected).abs() <= TOLERANCE, "{context}: {actual} differs from {expected}");
}
