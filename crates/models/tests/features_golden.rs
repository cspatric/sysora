#[cfg(test)]
mod golden {
    use std::path::PathBuf;

    use serde_json::Value;
    use sysora_models::{
        ExtractError, FeatureDef, FeatureSet, Missing, Reading, SPEC_ID, SPEC_VERSION,
    };

    fn document() -> Value {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../ml/tests/fixtures/features/golden-v1.json");
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    enum Owned {
        Ready(Vec<f64>),
        Insufficient(usize, usize),
        Unavailable,
    }

    fn number(value: &Value) -> f64 {
        match value {
            Value::String(text) if text == "nan" => f64::NAN,
            Value::String(text) if text == "inf" => f64::INFINITY,
            other => other.as_f64().unwrap(),
        }
    }

    fn reading(value: &Value) -> Owned {
        match value["state"].as_str().unwrap() {
            "ready" => {
                Owned::Ready(value["values"].as_array().unwrap().iter().map(number).collect())
            }
            "insufficient" => Owned::Insufficient(
                usize::try_from(value["have"].as_u64().unwrap()).unwrap(),
                usize::try_from(value["need"].as_u64().unwrap()).unwrap(),
            ),
            "unavailable" => Owned::Unavailable,
            other => panic!("unknown reading state {other}"),
        }
    }

    fn state(value: &Value) -> Missing {
        match value["state"].as_str().unwrap() {
            "insufficient" => Missing::Insufficient {
                have: usize::try_from(value["have"].as_u64().unwrap()).unwrap(),
                need: usize::try_from(value["need"].as_u64().unwrap()).unwrap(),
            },
            "unavailable" => Missing::Unavailable,
            "non_finite" => Missing::NonFinite,
            "no_clock" => Missing::NoClock,
            other => panic!("unknown missing state {other}"),
        }
    }

    #[test]
    fn the_file_names_the_spec_this_build_implements() {
        let document = document();
        assert_eq!(document["spec"], SPEC_ID);
        assert_eq!(document["version"], SPEC_VERSION);
        assert!(document["cases"].as_array().unwrap().len() >= 20);
    }

    #[test]
    fn every_golden_case_matches_the_python_implementation() {
        let document = document();
        let tolerance = document["tolerance"].as_f64().unwrap();
        for case in document["cases"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let defs: Vec<FeatureDef> = case["features"]
                .as_array()
                .unwrap()
                .iter()
                .map(|item| serde_json::from_value(item.clone()).unwrap())
                .collect();
            let set = FeatureSet::new(defs).unwrap_or_else(|error| panic!("{name}: {error}"));
            let owned: Vec<Owned> =
                case["readings"].as_array().unwrap().iter().map(reading).collect();
            let readings: Vec<Reading<'_>> = owned
                .iter()
                .map(|item| match item {
                    Owned::Ready(values) => Reading::Ready(values),
                    Owned::Insufficient(have, need) => {
                        Reading::Insufficient { have: *have, need: *need }
                    }
                    Owned::Unavailable => Reading::Unavailable,
                })
                .collect();
            let clock = case["clock"].as_f64();
            let result = set.extract(&readings, clock);
            let expected = &case["expected"];
            if let Some(error) = expected.get("error") {
                let feature = usize::try_from(error["feature"].as_u64().unwrap()).unwrap();
                assert_eq!(
                    result,
                    Err(ExtractError::NotReady { feature, state: state(&error["state"]) }),
                    "{name}"
                );
                continue;
            }
            let extraction = result.unwrap_or_else(|error| panic!("{name}: {error}"));
            let values = expected["values"].as_array().unwrap();
            assert_eq!(extraction.values.len(), values.len(), "{name}");
            for (index, (actual, wanted)) in extraction.values.iter().zip(values).enumerate() {
                let wanted = wanted.as_f64().unwrap();
                assert!(
                    (f64::from(*actual) - wanted).abs() <= tolerance,
                    "{name}[{index}]: {actual} differs from {wanted}"
                );
            }
            let wanted_missing: Vec<(usize, Missing)> = expected["missing"]
                .as_array()
                .unwrap()
                .iter()
                .map(|item| {
                    (
                        usize::try_from(item["feature"].as_u64().unwrap()).unwrap(),
                        state(&item["state"]),
                    )
                })
                .collect();
            assert_eq!(extraction.missing, wanted_missing, "{name}");
        }
    }
}
