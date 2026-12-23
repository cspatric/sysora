#[cfg(test)]
mod pack_v2 {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use serde_json::Value;
    use sysora_models::{
        ManifestProblem, MemoryBudget, Mode, Model, ModelPack, Network, PackError, Reading,
        Rejection, Tier,
    };

    const TOLERANCE: f64 = 2e-5;

    fn fixture() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ml/tests/fixtures/pack2")
    }

    fn expected() -> Value {
        serde_json::from_slice(&fs::read(fixture().join("expected.json")).unwrap()).unwrap()
    }

    fn copy_to(directory: &Path) {
        for entry in fs::read_dir(fixture()).unwrap() {
            let path = entry.unwrap().path();
            fs::copy(&path, directory.join(path.file_name().unwrap())).unwrap();
        }
    }

    fn close(actual: f64, wanted: f64, context: &str) {
        assert!(
            (actual - wanted).abs() <= TOLERANCE * wanted.abs().max(1.0),
            "{context}: {actual} differs from {wanted}"
        );
    }

    #[test]
    fn the_manifest_names_modes_versions_outputs_and_the_card() {
        let pack = ModelPack::open(fixture()).unwrap();
        let manifest = pack.manifest();
        assert_eq!(manifest.schema, 2);
        let shadow = manifest.entry("gru-shadow").unwrap();
        assert_eq!(shadow.mode, Mode::Shadow);
        assert_eq!(shadow.version.as_deref(), Some("2"));
        assert_eq!(shadow.card.as_deref(), Some("MODEL_CARD.md"));
        assert_eq!(shadow.tier, Tier::Predictor);
        assert_eq!(shadow.spec.as_ref().unwrap().id, "sysora.features");
        let names: Vec<&str> = shadow.outputs.iter().map(|output| output.name.as_str()).collect();
        assert_eq!(names, ["pressure", "saturation", "stall"]);
        assert!(shadow.outputs[2].thresholds.is_none());
        assert_eq!(manifest.entry("tcn-active").unwrap().mode, Mode::Active);
    }

    #[test]
    fn every_digest_verifies_and_every_model_loads() {
        let pack = ModelPack::open(fixture()).unwrap();
        assert!(pack.verify().iter().all(sysora_models::Verification::is_verified));
        let report = pack.load_at(MemoryBudget::from_megabytes(100), Duration::from_secs(1));
        assert_eq!(report.rejected, Vec::new());
        assert_eq!(report.loaded.len(), 4);
        let summary = report.summary();
        let gru = summary.loaded.iter().find(|model| model.id == "gru-shadow").unwrap();
        assert_eq!(gru.architecture, "gru");
        assert_eq!(gru.mode, Mode::Shadow);
        assert_eq!(gru.outputs.len(), 3);
    }

    #[test]
    fn features_networks_and_calibration_reproduce_the_python_pipeline() {
        let pack = ModelPack::open(fixture()).unwrap();
        let report = pack.load(MemoryBudget::from_megabytes(100));
        let document = expected();
        for loaded in &report.loaded {
            let model = &document["models"][loaded.entry.id.as_str()];
            assert_eq!(model["mode"], loaded.entry.mode.name());
            let set = loaded.entry.feature_set().unwrap();
            for (index, case) in model["cases"].as_array().unwrap().iter().enumerate() {
                let rows: Vec<Vec<f64>> = case["readings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|row| {
                        row.as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect()
                    })
                    .collect();
                let readings: Vec<Reading<'_>> =
                    rows.iter().map(|row| Reading::Ready(row)).collect();
                let extraction = set.extract(&readings, None).unwrap();
                let output = loaded.network.predict(&extraction.values).unwrap();
                for (position, spec) in loaded.entry.outputs.iter().enumerate() {
                    let context = format!("{} case {index} {}", loaded.entry.id, spec.name);
                    let raw = f64::from(output[position]);
                    close(raw, case["raw"][position].as_f64().unwrap(), &context);
                    close(
                        spec.calibration.apply(raw),
                        case["calibrated"][position].as_f64().unwrap(),
                        &context,
                    );
                }
            }
        }
    }

    #[test]
    fn a_model_trained_at_another_interval_is_rejected() {
        let pack = ModelPack::open(fixture()).unwrap();
        let report = pack.load_at(MemoryBudget::from_megabytes(100), Duration::from_secs(10));
        assert!(report.loaded.is_empty());
        assert!(
            report
                .rejected
                .iter()
                .all(|rejected| matches!(rejected.reason, Rejection::IntervalMismatch { .. }))
        );
    }

    #[test]
    fn a_pack_cannot_use_more_memory_than_the_budget_allows() {
        let pack = ModelPack::open(fixture()).unwrap();
        let report = pack.load(MemoryBudget::from_megabytes(0));
        assert!(report.loaded.is_empty());
        assert_eq!(report.rejected.len(), 4);
    }

    #[test]
    fn a_tampered_weight_file_is_rejected_by_its_digest() {
        let directory = tempfile::tempdir().unwrap();
        copy_to(directory.path());
        let path = directory.path().join("tcn-active.safetensors");
        let mut bytes = fs::read(&path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0x01;
        fs::write(&path, bytes).unwrap();
        let report =
            ModelPack::open(directory.path()).unwrap().load(MemoryBudget::from_megabytes(100));
        assert_eq!(report.loaded.len(), 3);
        assert!(matches!(report.rejected[0].reason, Rejection::HashMismatch { .. }));
        assert_eq!(report.rejected[0].id, "tcn-active");
    }

    fn rewrite(replace: &str, with: &str) -> PackError {
        let directory = tempfile::tempdir().unwrap();
        copy_to(directory.path());
        let path = directory.path().join("manifest.toml");
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains(replace), "{replace}");
        fs::write(&path, text.replacen(replace, with, 1)).unwrap();
        ModelPack::open(directory.path()).unwrap_err()
    }

    #[test]
    fn manifests_the_build_cannot_trust_are_refused() {
        assert!(matches!(
            rewrite("spec_version = 1", "spec_version = 9"),
            PackError::Invalid(ManifestProblem::Spec { version: 9, .. })
        ));
        assert!(matches!(
            rewrite("name = \"stall\"", "name = \"saturation\""),
            PackError::Invalid(ManifestProblem::OutputName { .. })
        ));
        assert!(matches!(
            rewrite("kind = \"identity\"", "kind = \"logistic\", scale = 0.0, center = 0.0"),
            PackError::Invalid(ManifestProblem::Calibration { .. })
        ));
        assert!(matches!(rewrite("mode = \"shadow\"", "mode = \"loud\""), PackError::Parse { .. }));
        assert!(matches!(
            rewrite("precision = \"f16\"", "precision = \"f16\"\nbogus = 1"),
            PackError::Parse { .. }
        ));
        assert!(matches!(
            rewrite(
                "card = \"MODEL_CARD.md\"\n\n[model.input]",
                "card = \"../x.md\"\n\n[model.input]"
            ),
            PackError::Invalid(ManifestProblem::UnsafeFileName { .. })
        ));
    }

    #[test]
    fn the_wrong_precision_for_the_file_is_rejected_when_loading() {
        let directory = tempfile::tempdir().unwrap();
        copy_to(directory.path());
        let path = directory.path().join("manifest.toml");
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, text.replacen("precision = \"f16\"", "precision = \"f32\"", 1)).unwrap();
        let report =
            ModelPack::open(directory.path()).unwrap().load(MemoryBudget::from_megabytes(100));
        assert_eq!(report.rejected.len(), 1);
        assert_eq!(report.rejected[0].id, "gru-half");
        assert!(matches!(report.rejected[0].reason, Rejection::InvalidWeights(_)));
    }

    #[test]
    fn an_unknown_architecture_rejects_only_that_model() {
        let directory = tempfile::tempdir().unwrap();
        copy_to(directory.path());
        let path = directory.path().join("manifest.toml");
        let text = fs::read_to_string(&path).unwrap();
        fs::write(
            &path,
            text.replacen("architecture = \"tcn\"", "architecture = \"transformer\"", 1),
        )
        .unwrap();
        let report =
            ModelPack::open(directory.path()).unwrap().load(MemoryBudget::from_megabytes(100));
        assert_eq!(report.loaded.len(), 3);
        assert_eq!(
            report.rejected[0].reason,
            Rejection::UnsupportedArchitecture("transformer".to_owned())
        );
    }

    #[test]
    fn the_shipped_schema_one_pack_still_loads_unchanged() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../models/sysora-trained");
        let pack = ModelPack::open(root).unwrap();
        assert_eq!(pack.manifest().schema, 1);
        let report = pack.load_at(MemoryBudget::from_megabytes(100), Duration::from_secs(10));
        assert_eq!(report.rejected, Vec::new());
        assert_eq!(report.loaded.len(), 3);
        for loaded in &report.loaded {
            assert!(matches!(loaded.network, Network::Dense(_)));
            assert_eq!(loaded.entry.mode, Mode::Active);
            assert_eq!(loaded.entry.outputs.len(), 0);
            assert!(loaded.entry.features.is_none());
            assert_eq!(loaded.network.output_len(), 1);
        }
    }
}
