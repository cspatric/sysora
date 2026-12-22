use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysora_telemetry::Timestamp;

pub const MIN_POINTS_FLOOR: usize = 5;
pub const MAX_HORIZON: Duration = Duration::from_secs(30 * 24 * 3_600);

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    #[default]
    Auto,
    Robust,
    Damped,
}

impl Method {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Robust, Self::Damped];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Robust => "robust",
            Self::Damped => "damped",
        }
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeasonalMode {
    #[default]
    Auto,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub method: Method,
    pub seasonal: SeasonalMode,
    pub min_points: usize,
    pub min_span: Duration,
    pub gap_factor: Option<f64>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            method: Method::Auto,
            seasonal: SeasonalMode::Auto,
            min_points: 30,
            min_span: Duration::from_secs(30 * 60),
            gap_factor: Some(6.0),
        }
    }
}

impl Settings {
    #[must_use]
    pub fn method(mut self, method: Method) -> Self {
        self.method = method;
        self
    }

    #[must_use]
    pub fn seasonal(mut self, seasonal: SeasonalMode) -> Self {
        self.seasonal = seasonal;
        self
    }

    #[must_use]
    pub fn needing(mut self, min_points: usize, min_span: Duration) -> Self {
        self.min_points = min_points;
        self.min_span = min_span;
        self
    }

    #[must_use]
    pub fn gap_factor(mut self, gap_factor: Option<f64>) -> Self {
        self.gap_factor = gap_factor;
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Heading {
    Falling,
    Rising,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Target {
    pub limit: Option<f64>,
    pub heading: Option<Heading>,
    pub horizon: Duration,
    pub now: Option<Timestamp>,
}

impl Target {
    pub fn new(limit: Option<f64>, horizon: Duration) -> Self {
        Self { limit, heading: None, horizon: horizon.min(MAX_HORIZON), now: None }
    }

    #[must_use]
    pub fn heading(mut self, heading: Option<Heading>) -> Self {
        self.heading = heading;
        self
    }

    #[must_use]
    pub fn at(mut self, now: Timestamp) -> Self {
        self.now = Some(now);
        self
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{MAX_HORIZON, Method, Settings, Target};

    #[test]
    fn the_defaults_ask_for_thirty_minutes_and_thirty_points() {
        let settings = Settings::default();
        assert_eq!(settings.method, Method::Auto);
        assert_eq!(settings.min_points, 30);
        assert_eq!(settings.min_span, Duration::from_secs(1_800));
        assert_eq!(settings.gap_factor, Some(6.0));
    }

    #[test]
    fn a_horizon_beyond_thirty_days_is_capped() {
        let target = Target::new(Some(0.0), Duration::from_secs(400 * 24 * 3_600));
        assert_eq!(target.horizon, MAX_HORIZON);
    }

    #[test]
    fn methods_serialize_by_their_names() {
        for method in Method::ALL {
            assert_eq!(serde_json::to_string(&method).unwrap(), format!("\"{}\"", method.as_str()));
        }
    }
}
