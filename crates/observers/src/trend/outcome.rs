use serde::Serialize;
use sysora_event_engine::Interruption;
use sysora_telemetry::Timestamp;

use crate::history::Source;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Model {
    TheilSen,
    DampedTrend,
}

impl Model {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TheilSen => "theil_sen",
            Self::DampedTrend => "damped_trend",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Slope {
    pub per_second: f64,
    pub low: f64,
    pub high: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Spread {
    pub median: f64,
    pub low: f64,
    pub high: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct TimeToLimit {
    pub median_seconds: f64,
    pub earliest_seconds: f64,
    pub latest_seconds: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reach {
    Within,
    Possible,
    Beyond,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum NotExhausting {
    MovingAway,
    Saturating { asymptote: f64 },
    BeyondHorizon,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoTrend {
    Constant,
    SlopeIncludesZero,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Verdict {
    #[serde(rename = "forecast")]
    Exhausting {
        time: TimeToLimit,
        reach: Reach,
    },
    #[serde(rename = "not_exhausting_within_horizon")]
    NotExhausting {
        #[serde(flatten)]
        why: NotExhausting,
        time: Option<TimeToLimit>,
    },
    NoTrend {
        reason: NoTrend,
    },
    LimitReached {
        by: f64,
    },
    LimitUnknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Curvature {
    None,
    Decelerating,
    Accelerating,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Seasonality {
    Applied { period_seconds: f64, amplitude: f64, noise_ratio: f64 },
    Off,
    FewerThanTwoPeriods { span_seconds: f64 },
    SparseBins,
    NoDailyPattern { noise_ratio: f64 },
    DampedTrendRequested,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    High,
    Medium,
    Low,
}

impl Confidence {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Downgrade {
    Accelerating,
    LevelMisfit,
    FarExtrapolation,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Assurance {
    pub confidence: Confidence,
    pub relative_width: Option<f64>,
    pub effective_samples: f64,
    pub downgrades: Vec<Downgrade>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct GapNote {
    pub at: Timestamp,
    pub seconds: f64,
    pub allowed_seconds: f64,
    pub set_aside_points: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct WindowUsed {
    pub from: Timestamp,
    pub to: Timestamp,
    pub span_seconds: f64,
    pub points: usize,
    pub fitted_points: usize,
    pub source: Source,
    pub resolution_seconds: u32,
    pub bounded_by: Option<Interruption>,
    pub gap: Option<GapNote>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Prediction {
    pub model: Model,
    pub window: WindowUsed,
    pub samples: usize,
    pub effective_samples: f64,
    pub level: f64,
    pub slope: Slope,
    pub residual_scale: f64,
    pub limit: Option<f64>,
    pub at_horizon: Spread,
    pub verdict: Verdict,
    pub curvature: Curvature,
    pub seasonality: Seasonality,
    pub assurance: Option<Assurance>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Shortage {
    pub found_points: usize,
    pub found_span_seconds: f64,
    pub needed_points: usize,
    pub needed_span_seconds: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Unfitted {
    InsufficientHistory {
        #[serde(flatten)]
        shortage: Shortage,
    },
    SeriesReset {
        at: Timestamp,
        reason: sysora_telemetry::GapReason,
        #[serde(flatten)]
        shortage: Shortage,
    },
    GapTooLarge {
        at: Timestamp,
        gap_seconds: f64,
        allowed_seconds: f64,
        #[serde(flatten)]
        shortage: Shortage,
    },
    NotFinite,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Fitted(Box<Prediction>),
    Unfitted(Unfitted),
}

impl Answer {
    pub fn state(&self) -> &'static str {
        match self {
            Self::Fitted(prediction) => match prediction.verdict {
                Verdict::Exhausting { .. } => "forecast",
                Verdict::NotExhausting { .. } => "not_exhausting_within_horizon",
                Verdict::NoTrend { .. } => "no_trend",
                Verdict::LimitReached { .. } => "limit_reached",
                Verdict::LimitUnknown => "limit_unknown",
            },
            Self::Unfitted(Unfitted::InsufficientHistory { .. }) => "insufficient_history",
            Self::Unfitted(Unfitted::SeriesReset { .. }) => "series_reset",
            Self::Unfitted(Unfitted::GapTooLarge { .. }) => "gap_too_large",
            Self::Unfitted(Unfitted::NotFinite) => "not_finite",
        }
    }

    pub fn prediction(&self) -> Option<&Prediction> {
        match self {
            Self::Fitted(prediction) => Some(prediction),
            Self::Unfitted(_) => None,
        }
    }

    pub fn exhausts_within_horizon(&self) -> bool {
        matches!(
            self.prediction().map(|prediction| prediction.verdict),
            Some(Verdict::Exhausting { reach: Reach::Within, .. })
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{NoTrend, NotExhausting, Reach, TimeToLimit, Verdict};

    #[test]
    fn a_verdict_serializes_with_its_state_name_first() {
        let time =
            TimeToLimit { median_seconds: 10.0, earliest_seconds: 5.0, latest_seconds: None };
        let forecast =
            serde_json::to_value(Verdict::Exhausting { time, reach: Reach::Within }).unwrap();
        assert_eq!(forecast["state"], "forecast");
        assert_eq!(forecast["reach"], "within");
        assert!(forecast["time"]["latest_seconds"].is_null());
        let away = serde_json::to_value(Verdict::NotExhausting {
            why: NotExhausting::MovingAway,
            time: None,
        })
        .unwrap();
        assert_eq!(away["state"], "not_exhausting_within_horizon");
        assert_eq!(away["reason"], "moving_away");
        let flat = serde_json::to_value(Verdict::NoTrend { reason: NoTrend::Constant }).unwrap();
        assert_eq!(flat["state"], "no_trend");
        assert_eq!(flat["reason"], "constant");
        assert_eq!(serde_json::to_value(Verdict::LimitUnknown).unwrap()["state"], "limit_unknown");
        let reached = serde_json::to_value(Verdict::LimitReached { by: 3.0 }).unwrap();
        assert_eq!(
            (reached["state"].as_str(), reached["by"].as_f64()),
            (Some("limit_reached"), Some(3.0))
        );
    }
}
