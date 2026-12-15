#[cfg(test)]
mod support;

use support::{MODEL_ID, assert_close, expected, fixture_root, loaded};
use sysora_models::{Activation, Model, ModelPack, Tier};

#[test]
fn the_pack_written_by_the_python_tooling_verifies() {
    let pack = ModelPack::open(fixture_root()).unwrap();
    let verdicts = pack.verify();
    assert_eq!(verdicts.len(), 1);
    assert_eq!(verdicts[0].id, MODEL_ID);
    assert!(verdicts[0].is_verified(), "{:?}", verdicts[0].failure);
}

#[test]
fn the_manifest_describes_the_model_the_expectations_refer_to() {
    let model = loaded();
    assert_eq!(expected().model, MODEL_ID);
    assert_eq!(model.entry.id, MODEL_ID);
    assert_eq!(model.entry.tier, Tier::Nano);
    assert_eq!(model.entry.input.window, 3);
    assert_eq!(model.entry.input.interval_ms, Some(1_000));
    assert_eq!(model.entry.input.features.len(), 2);
    assert_eq!(
        model.entry.activations,
        [Activation::Tanh, Activation::Identity, Activation::Relu, Activation::Sigmoid]
    );
    assert_eq!(model.network.input_len(), model.entry.input.input_len());
    assert_eq!(model.network.output_len(), 1);
}

#[test]
fn inference_reproduces_the_outputs_computed_in_python() {
    let model = loaded();
    let cases = expected().cases;
    assert!(!cases.is_empty());
    for (index, case) in cases.iter().enumerate() {
        let output = model.network.predict(&case.input).unwrap();
        assert_eq!(output.len(), 1);
        assert_close(output[0], case.output, &format!("case {index}"));
    }
}

#[test]
fn normalization_reproduces_the_values_computed_in_python() {
    let model = loaded();
    let normalizations = expected().normalizations;
    assert!(!normalizations.is_empty());
    for (index, check) in normalizations.iter().enumerate() {
        let feature = &model.entry.input.features[check.feature];
        assert_close(feature.normalize(check.raw), check.normalized, &format!("check {index}"));
    }
}
