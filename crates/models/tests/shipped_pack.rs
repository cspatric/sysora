use std::path::PathBuf;
use std::time::Duration;

use sysora_models::{MemoryBudget, Model, ModelPack};

const MODELS: [&str; 3] = ["nano-memory", "nano-cpu", "nano-io"];
const DEFAULT_BUDGET_MB: u64 = 100;
const DEFAULT_INTERVAL: Duration = Duration::from_secs(10);

fn shipped() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../models/sysora-trained")
}

#[test]
fn every_model_of_the_shipped_pack_matches_its_digest() {
    let pack = ModelPack::open(shipped()).unwrap();
    let verdicts = pack.verify();
    let ids: Vec<&str> = verdicts.iter().map(|verdict| verdict.id.as_str()).collect();
    assert_eq!(ids, MODELS);
    for verdict in &verdicts {
        assert!(verdict.is_verified(), "{}: {:?}", verdict.id, verdict.failure);
    }
}

#[test]
fn the_shipped_pack_loads_at_the_default_interval_and_budget() {
    let pack = ModelPack::open(shipped()).unwrap();
    assert_eq!(pack.manifest().name, "sysora-trained");
    let report = pack.load_at(MemoryBudget::from_megabytes(DEFAULT_BUDGET_MB), DEFAULT_INTERVAL);
    assert!(report.rejected.is_empty(), "{:?}", report.rejected);
    let ids: Vec<&str> = report.loaded.iter().map(|model| model.entry.id.as_str()).collect();
    assert_eq!(ids, MODELS);
    for model in &report.loaded {
        let input = vec![0.0; model.entry.input.input_len()];
        let output = model.network.predict(&input).unwrap();
        assert_eq!(output.len(), 1);
        assert!((0.0..=1.0).contains(&output[0]), "{}: {}", model.entry.id, output[0]);
    }
}
