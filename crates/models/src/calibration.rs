use serde::{Deserialize, Serialize};

use crate::Thresholds;

pub const MAX_PERCENTILE_POINTS: usize = 1025;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Calibration {
    #[default]
    Identity,
    Logistic {
        center: f64,
        scale: f64,
    },
    Percentile {
        points: Vec<f64>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CalibrationProblem {
    #[error("the logistic scale must be a positive finite number and the center finite")]
    Logistic,
    #[error("a percentile table needs between 2 and {MAX_PERCENTILE_POINTS} finite points")]
    PercentileSize,
    #[error("the percentile points must not decrease")]
    PercentileOrder,
}

impl Calibration {
    pub fn validate(&self) -> Result<(), CalibrationProblem> {
        match self {
            Self::Identity => Ok(()),
            Self::Logistic { center, scale } => {
                if center.is_finite() && scale.is_finite() && *scale > 0.0 {
                    Ok(())
                } else {
                    Err(CalibrationProblem::Logistic)
                }
            }
            Self::Percentile { points } => {
                if points.len() < 2
                    || points.len() > MAX_PERCENTILE_POINTS
                    || !points.iter().all(|point| point.is_finite())
                {
                    return Err(CalibrationProblem::PercentileSize);
                }
                if points.windows(2).any(|pair| pair[1] < pair[0]) {
                    return Err(CalibrationProblem::PercentileOrder);
                }
                Ok(())
            }
        }
    }

    #[allow(clippy::cast_precision_loss)]
    pub fn apply(&self, raw: f64) -> f64 {
        match self {
            Self::Identity => raw.clamp(0.0, 1.0),
            Self::Logistic { center, scale } => 1.0 / (1.0 + (-(raw - center) / scale).exp()),
            Self::Percentile { points } => {
                let (Some(first), Some(last)) = (points.first(), points.last()) else {
                    return 0.0;
                };
                if raw <= *first {
                    return 0.0;
                }
                if raw >= *last {
                    return 1.0;
                }
                let upper = points.partition_point(|point| *point <= raw);
                let lower = upper - 1;
                let fraction = (raw - points[lower]) / (points[upper] - points[lower]);
                (lower as f64 + fraction) / (points.len() - 1) as f64
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputSpec {
    pub name: String,
    #[serde(default)]
    pub thresholds: Option<Thresholds>,
    #[serde(default)]
    pub calibration: Calibration,
}

#[cfg(test)]
mod tests {
    use super::{Calibration, CalibrationProblem};

    fn table() -> Calibration {
        Calibration::Percentile { points: vec![0.0, 1.0, 2.0, 4.0, 8.0] }
    }

    #[test]
    fn identity_clamps_to_the_unit_interval() {
        assert_eq!(Calibration::Identity.apply(0.25), 0.25);
        assert_eq!(Calibration::Identity.apply(-3.0), 0.0);
        assert_eq!(Calibration::Identity.apply(7.0), 1.0);
    }

    #[test]
    fn logistic_is_one_half_at_its_center() {
        let calibration = Calibration::Logistic { center: 2.0, scale: 0.5 };
        assert_eq!(calibration.apply(2.0), 0.5);
        assert!((calibration.apply(3.0) - 1.0 / (1.0 + (-2.0_f64).exp())).abs() < 1e-12);
        assert!(calibration.apply(-1e9) >= 0.0 && calibration.apply(1e9) <= 1.0);
    }

    #[test]
    fn percentile_maps_raw_values_to_their_rank() {
        let table = table();
        assert_eq!(table.apply(-5.0), 0.0);
        assert_eq!(table.apply(0.0), 0.0);
        assert_eq!(table.apply(1.0), 0.25);
        assert_eq!(table.apply(3.0), 0.625);
        assert_eq!(table.apply(8.0), 1.0);
        assert_eq!(table.apply(100.0), 1.0);
    }

    #[test]
    fn percentile_with_flat_segments_stays_finite_and_monotone() {
        let table = Calibration::Percentile { points: vec![1.0, 1.0, 1.0, 2.0] };
        let mut previous = 0.0;
        for step in 0..=40 {
            let value = table.apply(0.5 + f64::from(step) * 0.05);
            assert!(value.is_finite() && value >= previous);
            previous = value;
        }
        assert!(table.validate().is_ok());
    }

    #[test]
    fn validation_names_the_problem() {
        let bad = |calibration: Calibration| calibration.validate().unwrap_err();
        assert_eq!(
            bad(Calibration::Logistic { center: 0.0, scale: 0.0 }),
            CalibrationProblem::Logistic
        );
        assert_eq!(
            bad(Calibration::Logistic { center: f64::NAN, scale: 1.0 }),
            CalibrationProblem::Logistic
        );
        assert_eq!(
            bad(Calibration::Percentile { points: vec![1.0] }),
            CalibrationProblem::PercentileSize
        );
        assert_eq!(
            bad(Calibration::Percentile { points: vec![0.0, f64::INFINITY] }),
            CalibrationProblem::PercentileSize
        );
        assert_eq!(
            bad(Calibration::Percentile { points: vec![1.0, 0.0] }),
            CalibrationProblem::PercentileOrder
        );
        assert!(Calibration::Identity.validate().is_ok());
        assert!(table().validate().is_ok());
    }
}
