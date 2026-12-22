#[cfg(test)]
mod golden {
    use std::fmt::Write as _;
    use std::path::PathBuf;
    use std::time::Instant;

    use serde_json::Value;
    use sysora_models::{Activation, Architecture, Model, Network, Precision, WeightsError};

    const TOLERANCE: f64 = 2e-5;
    const LATENCY_TARGET_MS: f64 = 5.0;
    const RUNS: usize = 200;

    fn directory() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../ml/tests/fixtures/architectures")
    }

    fn expected() -> Value {
        serde_json::from_slice(&std::fs::read(directory().join("expected.json")).unwrap()).unwrap()
    }

    fn activations(model: &Value) -> Vec<Activation> {
        model["activations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| serde_json::from_value(name.clone()).unwrap())
            .collect()
    }

    fn inputs(case: &Value) -> Vec<f32> {
        case["input"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| serde_json::from_value::<f32>(v.clone()).unwrap())
            .collect()
    }

    fn load(name: &str, architecture: Architecture, precision: Precision) -> Network {
        let model = &expected()["models"][name];
        let bytes = std::fs::read(directory().join(model["file"].as_str().unwrap())).unwrap();
        let input_len = model["cases"][0]["input"].as_array().unwrap().len();
        Network::from_safetensors(architecture, &bytes, &activations(model), precision, input_len)
            .unwrap()
    }

    fn check(name: &str, architecture: Architecture, precision: Precision) {
        let network = load(name, architecture, precision);
        let model = &expected()["models"][name];
        assert_eq!(network.architecture(), architecture);
        for (index, case) in model["cases"].as_array().unwrap().iter().enumerate() {
            let output = network.predict(&inputs(case)).unwrap();
            let wanted: Vec<f64> =
                case["output"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
            assert_eq!(output.len(), wanted.len(), "{name} case {index}");
            for (actual, wanted) in output.iter().zip(&wanted) {
                assert!(
                    (f64::from(*actual) - wanted).abs() <= TOLERANCE * wanted.abs().max(1.0),
                    "{name} case {index}: {actual} differs from {wanted}"
                );
            }
        }
    }

    #[test]
    fn the_gru_reproduces_the_numpy_reference() {
        check("gru", Architecture::Gru, Precision::F32);
    }

    #[test]
    fn the_tcn_reproduces_the_numpy_reference() {
        check("tcn", Architecture::Tcn, Precision::F32);
    }

    #[test]
    fn the_autoencoder_reproduces_the_numpy_reference() {
        check("autoencoder", Architecture::Autoencoder, Precision::F32);
    }

    #[test]
    fn half_precision_weights_reproduce_the_reference_on_the_rounded_weights() {
        check("gru-f16", Architecture::Gru, Precision::F16);
    }

    #[test]
    fn a_file_in_the_other_precision_is_refused() {
        let model = &expected()["models"]["gru-f16"];
        let bytes = std::fs::read(directory().join("gru-f16.safetensors")).unwrap();
        let error = Network::from_safetensors(
            Architecture::Gru,
            &bytes,
            &activations(model),
            Precision::F32,
            24,
        )
        .unwrap_err();
        assert!(matches!(error, WeightsError::Dtype { .. }), "{error}");
    }

    #[test]
    fn an_input_length_the_channels_do_not_divide_is_refused() {
        let model = &expected()["models"]["gru"];
        let bytes = std::fs::read(directory().join("gru.safetensors")).unwrap();
        let error = Network::from_safetensors(
            Architecture::Gru,
            &bytes,
            &activations(model),
            Precision::F32,
            25,
        )
        .unwrap_err();
        assert!(matches!(error, WeightsError::Shape { .. }), "{error}");
    }

    #[test]
    fn the_wrong_architecture_for_the_file_is_refused() {
        let model = &expected()["models"]["tcn"];
        let bytes = std::fs::read(directory().join("tcn.safetensors")).unwrap();
        let error = Network::from_safetensors(
            Architecture::Gru,
            &bytes,
            &activations(model),
            Precision::F32,
            24,
        )
        .unwrap_err();
        assert!(matches!(error, WeightsError::MissingTensor { .. }), "{error}");
    }

    #[test]
    fn inference_stays_under_the_latency_target_and_the_size_is_reported() {
        let mut report = String::new();
        for (name, architecture) in [
            ("gru", Architecture::Gru),
            ("tcn", Architecture::Tcn),
            ("autoencoder", Architecture::Autoencoder),
        ] {
            let network = load(name, architecture, Precision::F32);
            let input = inputs(&expected()["models"][name]["cases"][0]);
            let mut timings: Vec<f64> = (0..RUNS)
                .map(|_| {
                    let start = Instant::now();
                    let output = network.predict(&input).unwrap();
                    std::hint::black_box(output);
                    start.elapsed().as_secs_f64() * 1000.0
                })
                .collect();
            timings.sort_by(f64::total_cmp);
            let median = timings[RUNS / 2];
            assert!(median < LATENCY_TARGET_MS, "{name}: median {median} ms");
            writeln!(
                report,
                "{name} parameters={} memory_bytes={} median_ms={median:.4}",
                network.parameter_count(),
                network.memory_bytes()
            )
            .unwrap();
        }
        if let Some(path) = std::env::var_os("SYSORA_LATENCY_REPORT") {
            std::fs::write(path, report).unwrap();
        }
    }
}
