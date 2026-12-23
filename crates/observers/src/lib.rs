#![doc = include_str!("../README.md")]

mod anomaly;
mod baseline;
mod calibration;
mod config;
mod defaults;
mod episodes;
mod exhaustion;
mod finding;
mod forecast;
mod format;
mod history;
mod incident;
mod model;
mod observer;
mod pipeline;
mod rule;
mod shift;
mod statistic;
mod threshold;
pub mod trend;

#[cfg(test)]
mod testing;

pub use anomaly::{AnomalyObserver, AnomalyRule};
pub use baseline::Direction;
pub use calibration::{
    CHUNKS, CalibrationProblem, CalibrationReport, CalibrationState, HostCalibration,
    LEARNED_SCHEMA, LearnedEntry, MAX_LEARNED_ENTRIES, Restore,
};
pub use config::{ConfigError, ModelPolicy, ObserverSection, ObserversConfig, Restored};
pub use defaults::{default_anomaly_rules, default_forecast_rules, default_threshold_rules};
pub use episodes::{Episodes, Hysteresis, Transition, Vanished};
pub use exhaustion::{
    Calibration, Estimate, Estimator, Interval, Projection, Requirements, Shortfall, project,
};
pub use finding::{Domain, EvidenceWindow, Finding, Phase, Severity, Subject};
pub use forecast::{ForecastObserver, ForecastRule, MAX_LOOKBACK};
pub use history::{History, HistoryMode, Source, select as select_history};
pub use incident::{
    Incident, IncidentChange, IncidentConfig, IncidentEvent, IncidentTracker, Member,
};
pub use model::{ModelObserver, ModelObserverError, SCORE_METRIC, SHADOW_OBSERVER};
pub use observer::{Observer, Outcome, Outcomes, Output, Update};
pub use pipeline::{Fault, ObserverStats, Pipeline, PipelineOutput};
pub use rule::{Rule, RuleProblem};
pub use shift::{ShiftObserver, ShiftRule};
pub use threshold::{Comparison, Signal, ThresholdObserver, ThresholdRule};
