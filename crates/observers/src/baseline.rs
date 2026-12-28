use serde::{Deserialize, Serialize};
use sysora_event_engine::{Point, Window};

pub(crate) const MAD_TO_SIGMA: f64 = 1.4826;

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    #[default]
    Up,
    Down,
    Both,
}

impl Direction {
    pub(crate) fn apply(self, deviation: f64) -> f64 {
        match self {
            Self::Up => deviation,
            Self::Down => -deviation,
            Self::Both => deviation.abs(),
        }
    }

    pub(crate) const fn word(self) -> &'static str {
        match self {
            Self::Up => "above",
            Self::Down => "below",
            Self::Both => "away from",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Baseline {
    pub median: f64,
    pub scale: f64,
}

impl Baseline {
    pub(crate) fn of(history: &[Point], min_scale: f64) -> Option<Self> {
        let window = Window::new(history.to_vec());
        let median = window.median()?;
        let scale = (MAD_TO_SIGMA * window.mad()?).max(min_scale);
        Some(Self { median, scale })
    }

    pub(crate) fn deviation(&self, value: f64) -> f64 {
        (value - self.median) / self.scale
    }
}

#[cfg(test)]
mod tests {
    use sysora_event_engine::Point;
    use sysora_telemetry::Timestamp;

    use super::{Baseline, Direction};

    fn points(values: &[f64]) -> Vec<Point> {
        values
            .iter()
            .enumerate()
            .map(|(index, value)| Point {
                at: Timestamp::from_unix_millis(u64::try_from(index).unwrap() * 1_000),
                value: *value,
            })
            .collect()
    }

    #[test]
    fn the_baseline_uses_the_median_and_a_scaled_mad() {
        let baseline = Baseline::of(&points(&[1.0, 2.0, 3.0, 4.0, 5.0]), 0.0).unwrap();
        assert!((baseline.median - 3.0).abs() < 1e-9);
        assert!((baseline.scale - 1.4826).abs() < 1e-9);
        assert!((baseline.deviation(3.0 + 1.4826 * 2.0) - 2.0).abs() < 1e-9);
    }

    #[test]
    fn a_flat_history_falls_back_to_the_minimum_scale() {
        let baseline = Baseline::of(&points(&[7.0; 10]), 0.5).unwrap();
        assert!((baseline.scale - 0.5).abs() < 1e-9);
    }

    #[test]
    fn an_empty_history_has_no_baseline() {
        assert_eq!(Baseline::of(&[], 1.0), None);
    }

    #[test]
    fn directions_pick_the_watched_side() {
        assert!((Direction::Up.apply(3.0) - 3.0).abs() < 1e-9);
        assert!((Direction::Up.apply(-3.0) + 3.0).abs() < 1e-9);
        assert!((Direction::Down.apply(-3.0) - 3.0).abs() < 1e-9);
        assert!((Direction::Both.apply(-3.0) - 3.0).abs() < 1e-9);
    }
}
