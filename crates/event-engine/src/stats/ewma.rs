use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysora_telemetry::Timestamp;

use super::StatsError;

const MIN_HALF_LIFE_SECONDS: f64 = 0.001;
const MAX_HALF_LIFE_SECONDS: f64 = 365.0 * 24.0 * 3_600.0;
const MILLIS_PER_SECOND: f64 = 1_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EwmaOutcome {
    Accepted,
    NotFinite,
    OutOfOrder,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "EwmaState", into = "EwmaState")]
pub struct Ewma {
    half_life: f64,
    value: f64,
    last: Option<Timestamp>,
    observations: u64,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EwmaState {
    half_life_seconds: f64,
    value: f64,
    last: Option<Timestamp>,
    observations: u64,
}

impl TryFrom<EwmaState> for Ewma {
    type Error = StatsError;

    fn try_from(state: EwmaState) -> Result<Self, StatsError> {
        let mut ewma = Self::from_seconds(state.half_life_seconds)?;
        if !state.value.is_finite() {
            return Err(StatsError::State("the value is not finite"));
        }
        if (state.observations == 0) != state.last.is_none() {
            return Err(StatsError::State("the observation count and the last time disagree"));
        }
        ewma.value = state.value;
        ewma.last = state.last;
        ewma.observations = state.observations;
        Ok(ewma)
    }
}

impl From<Ewma> for EwmaState {
    fn from(ewma: Ewma) -> Self {
        Self {
            half_life_seconds: ewma.half_life,
            value: ewma.value,
            last: ewma.last,
            observations: ewma.observations,
        }
    }
}

impl Ewma {
    pub fn new(half_life: Duration) -> Result<Self, StatsError> {
        Self::from_seconds(half_life.as_secs_f64())
    }

    fn from_seconds(half_life: f64) -> Result<Self, StatsError> {
        if !(MIN_HALF_LIFE_SECONDS..=MAX_HALF_LIFE_SECONDS).contains(&half_life) {
            return Err(StatsError::HalfLife);
        }
        Ok(Self { half_life, value: 0.0, last: None, observations: 0 })
    }

    pub fn half_life(&self) -> Duration {
        Duration::from_secs_f64(self.half_life)
    }

    pub fn observations(&self) -> u64 {
        self.observations
    }

    pub fn last_at(&self) -> Option<Timestamp> {
        self.last
    }

    pub fn value(&self) -> Option<f64> {
        self.last.map(|_| self.value)
    }

    pub fn reset(&mut self) {
        self.value = 0.0;
        self.last = None;
        self.observations = 0;
    }

    pub fn update(&mut self, at: Timestamp, value: f64) -> EwmaOutcome {
        if !value.is_finite() {
            return EwmaOutcome::NotFinite;
        }
        match self.last {
            None => self.value = value,
            Some(last) => {
                if at < last {
                    return EwmaOutcome::OutOfOrder;
                }
                #[allow(clippy::cast_precision_loss)]
                let elapsed = at.as_unix_millis().saturating_sub(last.as_unix_millis()) as f64
                    / MILLIS_PER_SECOND;
                let keep = (-elapsed / self.half_life * std::f64::consts::LN_2).exp();
                self.value = keep.mul_add(self.value, (1.0 - keep) * value);
            }
        }
        self.last = Some(at);
        self.observations = self.observations.saturating_add(1);
        EwmaOutcome::Accepted
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sysora_telemetry::Timestamp;

    use super::{Ewma, EwmaOutcome};
    use crate::stats::StatsError;

    fn at(seconds: u64) -> Timestamp {
        Timestamp::from_unix_millis(seconds * 1_000)
    }

    fn ewma(half_life: u64) -> Ewma {
        Ewma::new(Duration::from_secs(half_life)).unwrap()
    }

    #[test]
    fn the_first_observation_is_the_value() {
        let mut ewma = ewma(60);
        assert_eq!(ewma.value(), None);
        assert_eq!(ewma.update(at(0), 7.0), EwmaOutcome::Accepted);
        assert_eq!(ewma.value(), Some(7.0));
        assert_eq!(ewma.observations(), 1);
    }

    #[test]
    fn one_half_life_after_a_step_the_value_is_halfway() {
        let mut ewma = ewma(60);
        ewma.update(at(0), 0.0);
        ewma.update(at(60), 100.0);
        assert!((ewma.value().unwrap() - 50.0).abs() < 1e-9);
    }

    #[test]
    fn the_response_to_a_step_does_not_depend_on_the_spacing() {
        let mut regular = ewma(60);
        let mut irregular = ewma(60);
        regular.update(at(0), 0.0);
        irregular.update(at(0), 0.0);
        for second in 1..=120 {
            regular.update(at(second), 10.0);
        }
        for second in [1, 2, 7, 8, 30, 31, 90, 119, 120] {
            irregular.update(at(second), 10.0);
        }
        let expected = 10.0 * (1.0 - 0.25);
        assert!((regular.value().unwrap() - expected).abs() < 1e-9);
        assert!((irregular.value().unwrap() - expected).abs() < 1e-9);
    }

    #[test]
    fn a_constant_input_stays_constant_whatever_the_spacing() {
        let mut ewma = ewma(30);
        for second in [0, 1, 5, 6, 100, 101, 4_000] {
            ewma.update(at(second), 3.5);
            assert!((ewma.value().unwrap() - 3.5).abs() < 1e-12);
        }
    }

    #[test]
    fn a_long_gap_forgets_the_past() {
        let mut ewma = ewma(10);
        ewma.update(at(0), 1_000.0);
        ewma.update(at(10_000), 5.0);
        assert!((ewma.value().unwrap() - 5.0).abs() < 1e-9);
    }

    #[test]
    fn a_repeated_instant_adds_nothing() {
        let mut ewma = ewma(60);
        ewma.update(at(5), 10.0);
        assert_eq!(ewma.update(at(5), 99.0), EwmaOutcome::Accepted);
        assert!((ewma.value().unwrap() - 10.0).abs() < 1e-12);
    }

    #[test]
    fn non_finite_values_are_refused_and_never_absorbed() {
        let mut ewma = ewma(60);
        ewma.update(at(0), 4.0);
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(ewma.update(at(10), bad), EwmaOutcome::NotFinite);
        }
        assert_eq!(ewma.value(), Some(4.0));
        assert_eq!(ewma.observations(), 1);
        assert_eq!(ewma.last_at(), Some(at(0)));
        ewma.update(at(60), 8.0);
        assert!((ewma.value().unwrap() - 6.0).abs() < 1e-9);
    }

    #[test]
    fn a_point_in_the_past_is_refused() {
        let mut ewma = ewma(60);
        ewma.update(at(100), 1.0);
        assert_eq!(ewma.update(at(99), 50.0), EwmaOutcome::OutOfOrder);
        assert_eq!(ewma.value(), Some(1.0));
    }

    #[test]
    fn extreme_values_stay_finite() {
        let mut ewma = ewma(60);
        ewma.update(at(0), f64::MAX);
        ewma.update(at(1), -f64::MAX);
        ewma.update(at(2), f64::MAX);
        assert!(ewma.value().unwrap().is_finite());
    }

    #[test]
    fn a_bad_half_life_is_refused() {
        for half_life in
            [Duration::ZERO, Duration::from_micros(1), Duration::from_secs(400 * 86_400)]
        {
            assert_eq!(Ewma::new(half_life).unwrap_err(), StatsError::HalfLife);
        }
    }

    #[test]
    fn reset_forgets_everything() {
        let mut ewma = ewma(60);
        ewma.update(at(0), 3.0);
        ewma.reset();
        assert_eq!(ewma.value(), None);
        assert_eq!(ewma.observations(), 0);
        ewma.update(at(0), 9.0);
        assert_eq!(ewma.value(), Some(9.0));
    }

    #[test]
    fn the_state_round_trips_and_a_hostile_state_is_refused() {
        let mut ewma = ewma(60);
        ewma.update(at(0), 3.0);
        ewma.update(at(20), 4.0);
        let text = serde_json::to_string(&ewma).unwrap();
        let back: Ewma = serde_json::from_str(&text).unwrap();
        assert_eq!(back, ewma);
        for hostile in [
            r#"{"half_life_seconds":0,"value":1,"last":0,"observations":1}"#,
            r#"{"half_life_seconds":60,"value":1e999,"last":0,"observations":1}"#,
            r#"{"half_life_seconds":60,"value":1,"last":null,"observations":3}"#,
            r#"{"half_life_seconds":60,"value":1,"last":5,"observations":0}"#,
            r#"{"half_life_seconds":-3,"value":1,"last":5,"observations":1}"#,
        ] {
            assert!(serde_json::from_str::<Ewma>(hostile).is_err(), "{hostile}");
        }
    }
}
