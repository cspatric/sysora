use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::InputProblem;

const CLIP: f64 = 10.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Feature {
    pub series: String,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    pub mean: f64,
    pub std: f64,
}

impl Feature {
    pub fn normalize(&self, raw: f64) -> f32 {
        narrow(((raw - self.mean) / self.std).clamp(-CLIP, CLIP))
    }

    fn can_normalize(&self) -> bool {
        self.mean.is_finite() && self.std.is_finite() && self.std > 0.0
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InputSpec {
    pub window: usize,
    pub features: Vec<Feature>,
    #[serde(default)]
    pub interval_ms: Option<u64>,
}

impl InputSpec {
    pub fn input_len(&self) -> usize {
        self.window.saturating_mul(self.features.len())
    }

    pub fn validate(&self) -> Result<(), InputProblem> {
        if self.window == 0 {
            return Err(InputProblem::EmptyWindow);
        }
        if self.features.is_empty() {
            return Err(InputProblem::NoFeatures);
        }
        if self.interval_ms == Some(0) {
            return Err(InputProblem::ZeroInterval);
        }
        for (index, feature) in self.features.iter().enumerate() {
            if feature.series.trim().is_empty() {
                return Err(InputProblem::EmptySeries { index });
            }
            if !feature.can_normalize() {
                return Err(InputProblem::Normalization { index });
            }
        }
        Ok(())
    }
}

#[allow(clippy::cast_possible_truncation)]
fn narrow(value: f64) -> f32 {
    value as f32
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{Feature, InputSpec};
    use crate::InputProblem;

    fn feature(series: &str, mean: f64, std: f64) -> Feature {
        Feature { series: series.to_owned(), labels: BTreeMap::new(), mean, std }
    }

    #[test]
    fn normalizes_to_standard_scores() {
        let feature = feature("mem.used_percent", 50.0, 10.0);
        assert!((feature.normalize(70.0) - 2.0).abs() < 1e-6);
        assert!((feature.normalize(50.0)).abs() < 1e-6);
    }

    #[test]
    fn clips_extreme_values() {
        let feature = feature("mem.used_percent", 0.0, 1.0);
        assert!((feature.normalize(1e9) - 10.0).abs() < 1e-6);
        assert!((feature.normalize(-1e9) + 10.0).abs() < 1e-6);
    }

    #[test]
    fn counts_the_flattened_input_length() {
        let spec = InputSpec {
            window: 12,
            features: vec![feature("a.b", 0.0, 1.0), feature("c.d", 0.0, 1.0)],
            interval_ms: None,
        };
        assert_eq!(spec.input_len(), 24);
        assert!(spec.validate().is_ok());
    }

    #[test]
    fn validation_names_the_first_problem() {
        let valid = feature("a.b", 0.0, 1.0);
        let empty_window =
            InputSpec { window: 0, features: vec![valid.clone()], interval_ms: None };
        assert_eq!(empty_window.validate().unwrap_err(), InputProblem::EmptyWindow);

        let no_features = InputSpec { window: 4, features: vec![], interval_ms: None };
        assert_eq!(no_features.validate().unwrap_err(), InputProblem::NoFeatures);

        let unnamed = InputSpec {
            window: 4,
            features: vec![valid.clone(), feature(" ", 0.0, 1.0)],
            interval_ms: None,
        };
        assert_eq!(unnamed.validate().unwrap_err(), InputProblem::EmptySeries { index: 1 });

        let flat =
            InputSpec { window: 4, features: vec![feature("a.b", 0.0, 0.0)], interval_ms: None };
        assert_eq!(flat.validate().unwrap_err(), InputProblem::Normalization { index: 0 });

        let nan = InputSpec {
            window: 4,
            features: vec![feature("a.b", f64::NAN, 1.0)],
            interval_ms: None,
        };
        assert_eq!(nan.validate().unwrap_err(), InputProblem::Normalization { index: 0 });

        let still = InputSpec { window: 4, features: vec![valid.clone()], interval_ms: Some(0) };
        assert_eq!(still.validate().unwrap_err(), InputProblem::ZeroInterval);

        let paced = InputSpec { window: 4, features: vec![valid], interval_ms: Some(10_000) };
        assert!(paced.validate().is_ok());
    }
}
