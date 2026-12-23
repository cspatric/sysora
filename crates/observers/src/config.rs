use std::time::Duration;

use serde::{Deserialize, Serialize};
use sysora_models::LoadedModel;
use thiserror::Error;

use crate::defaults::{default_anomaly_rules, default_forecast_rules, default_threshold_rules};
use crate::{
    AnomalyObserver, AnomalyRule, ForecastObserver, ForecastRule, HostCalibration, Hysteresis,
    IncidentConfig, LearnedEntry, ModelObserver, ModelObserverError, Pipeline, Restore, Rule,
    RuleProblem, ShiftObserver, ShiftRule, ThresholdObserver, ThresholdRule,
};

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("{observer} rule {id:?} is invalid: {problem}")]
    Rule { observer: &'static str, id: String, problem: RuleProblem },
    #[error("{observer} rule id {id:?} is defined more than once")]
    DuplicateRule { observer: &'static str, id: String },
    #[error("model {id:?} cannot be observed: {source}")]
    Model {
        id: String,
        #[source]
        source: ModelObserverError,
    },
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ObserverSection<R> {
    pub enabled: bool,
    pub defaults: bool,
    pub disable: Vec<String>,
    pub rules: Vec<R>,
}

impl<R> Default for ObserverSection<R> {
    fn default() -> Self {
        Self { enabled: true, defaults: true, disable: Vec::new(), rules: Vec::new() }
    }
}

impl<R: Rule> ObserverSection<R> {
    pub fn resolve(&self, defaults: Vec<R>) -> Vec<R> {
        let mut rules = if self.defaults { defaults } else { Vec::new() };
        rules.retain(|rule| !self.disable.iter().any(|id| id == rule.id()));
        for custom in &self.rules {
            match rules.iter_mut().find(|rule| rule.id() == custom.id()) {
                Some(existing) => *existing = custom.clone(),
                None => rules.push(custom.clone()),
            }
        }
        rules
    }

    fn checked(
        &self,
        observer: &'static str,
        defaults: Vec<R>,
    ) -> Result<Option<Vec<R>>, ConfigError> {
        if !self.enabled {
            return Ok(None);
        }
        let mut seen: Vec<&str> = Vec::new();
        for (index, custom) in self.rules.iter().enumerate() {
            let id = custom.id();
            if self.rules.iter().take(index).any(|earlier| earlier.id() == id) {
                return Err(ConfigError::DuplicateRule { observer, id: id.to_owned() });
            }
            seen.push(id);
        }
        let rules = self.resolve(defaults);
        for rule in &rules {
            rule.validate().map_err(|problem| ConfigError::Rule {
                observer,
                id: rule.id().to_owned(),
                problem,
            })?;
        }
        Ok(Some(rules))
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ObserversConfig {
    pub threshold: ObserverSection<ThresholdRule>,
    pub forecast: ObserverSection<ForecastRule>,
    pub anomaly: ObserverSection<AnomalyRule>,
    pub shift: ObserverSection<ShiftRule>,
    pub incidents: IncidentConfig,
}

#[derive(Clone, Debug)]
pub struct ModelPolicy {
    pub hysteresis: Hysteresis,
    pub cooldown: Duration,
    pub host: Option<HostCalibration>,
    pub learned: Vec<LearnedEntry>,
}

impl Default for ModelPolicy {
    fn default() -> Self {
        Self {
            hysteresis: Hysteresis::new(2, 3),
            cooldown: Duration::ZERO,
            host: None,
            learned: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Restored {
    pub restored: usize,
    pub settings_changed: usize,
    pub invalid: usize,
    pub unmatched: usize,
}

impl Restored {
    pub const fn ignored(&self) -> usize {
        self.settings_changed + self.invalid + self.unmatched
    }
}

impl ObserversConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        self.rules().map(|_| ())
    }

    pub fn pipeline(&self, models: Vec<LoadedModel>) -> Result<Pipeline, ConfigError> {
        self.pipeline_with(models, ModelPolicy::default()).map(|(pipeline, _)| pipeline)
    }

    pub fn pipeline_with(
        &self,
        models: Vec<LoadedModel>,
        mut policy: ModelPolicy,
    ) -> Result<(Pipeline, Restored), ConfigError> {
        let mut restored = Restored::default();
        let rules = self.rules()?;
        let mut pipeline = Pipeline::new();
        if !rules.threshold.is_empty() {
            pipeline.push(Box::new(ThresholdObserver::new(rules.threshold)));
        }
        if !rules.forecast.is_empty() {
            pipeline.push(Box::new(ForecastObserver::new(rules.forecast)));
        }
        if !rules.anomaly.is_empty() {
            pipeline.push(Box::new(AnomalyObserver::new(rules.anomaly)));
        }
        if !rules.shift.is_empty() {
            pipeline.push(Box::new(ShiftObserver::new(rules.shift)));
        }
        for loaded in models {
            let id = loaded.entry.id.clone();
            let observer = ModelObserver::from_loaded(loaded)
                .map_err(|source| ConfigError::Model { id, source })?
                .with_hysteresis(policy.hysteresis)
                .with_cooldown(policy.cooldown);
            let observer = match policy.host {
                Some(host) => {
                    let (observer, outcomes) =
                        observer.with_host_calibration(host, &mut policy.learned);
                    for outcome in outcomes {
                        match outcome {
                            Restore::Restored => restored.restored += 1,
                            Restore::SettingsChanged => restored.settings_changed += 1,
                            Restore::Invalid => restored.invalid += 1,
                        }
                    }
                    observer
                }
                None => observer,
            };
            pipeline.push(Box::new(observer));
        }
        restored.unmatched = policy.learned.len();
        Ok((pipeline, restored))
    }

    fn rules(&self) -> Result<ResolvedRules, ConfigError> {
        Ok(ResolvedRules {
            threshold: self
                .threshold
                .checked("threshold", default_threshold_rules())?
                .unwrap_or_default(),
            forecast: self
                .forecast
                .checked("forecast", default_forecast_rules())?
                .unwrap_or_default(),
            anomaly: self.anomaly.checked("anomaly", default_anomaly_rules())?.unwrap_or_default(),
            shift: self.shift.checked("shift", Vec::new())?.unwrap_or_default(),
        })
    }
}

struct ResolvedRules {
    threshold: Vec<ThresholdRule>,
    forecast: Vec<ForecastRule>,
    anomaly: Vec<AnomalyRule>,
    shift: Vec<ShiftRule>,
}

#[cfg(test)]
mod tests {
    use super::{ConfigError, ObserversConfig};
    use crate::defaults::default_threshold_rules;
    use crate::{Comparison, Domain, Rule, RuleProblem, ThresholdRule};

    fn custom_rule(id: &str) -> ThresholdRule {
        ThresholdRule::new(id, "Custom rule", "custom.metric", Domain::Other, Comparison::Above)
            .warn(1.0)
    }

    #[test]
    fn the_default_configuration_builds_a_pipeline_without_models() {
        let config = ObserversConfig::default();
        assert!(config.validate().is_ok());
        let pipeline = config.pipeline(Vec::new()).unwrap();
        let names: Vec<String> = pipeline.stats().into_iter().map(|stats| stats.name).collect();
        assert_eq!(names, ["threshold", "forecast", "anomaly"]);
    }

    #[test]
    fn a_section_can_be_switched_off() {
        let mut config = ObserversConfig::default();
        config.anomaly.enabled = false;
        config.forecast.enabled = false;
        let names: Vec<String> =
            config.pipeline(Vec::new()).unwrap().stats().into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["threshold"]);
    }

    #[test]
    fn default_rules_can_be_disabled_by_id() {
        let mut config = ObserversConfig::default();
        config.threshold.disable = vec!["cpu.iowait".to_owned(), "memory.high_usage".to_owned()];
        let rules = config.threshold.resolve(default_threshold_rules());
        assert_eq!(rules.len(), default_threshold_rules().len() - 2);
        assert!(rules.iter().all(|rule| rule.id != "cpu.iowait"));
    }

    #[test]
    fn custom_rules_are_added_and_override_defaults_with_the_same_id() {
        let mut config = ObserversConfig::default();
        let mut stricter = default_threshold_rules()
            .into_iter()
            .find(|rule| rule.id == "memory.high_usage")
            .unwrap();
        stricter.warning = Some(70.0);
        config.threshold.rules = vec![stricter, custom_rule("custom.one")];
        let rules = config.threshold.resolve(default_threshold_rules());
        assert_eq!(rules.len(), default_threshold_rules().len() + 1);
        let overridden = rules.iter().find(|rule| rule.id == "memory.high_usage").unwrap();
        assert_eq!(overridden.warning, Some(70.0));
        assert!(rules.iter().any(|rule| rule.id == "custom.one"));
    }

    #[test]
    fn turning_defaults_off_keeps_only_custom_rules() {
        let mut config = ObserversConfig::default();
        config.threshold.defaults = false;
        config.threshold.rules = vec![custom_rule("custom.one")];
        let rules = config.threshold.resolve(default_threshold_rules());
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].id(), "custom.one");
    }

    #[test]
    fn an_invalid_custom_rule_is_reported_with_its_id() {
        let mut config = ObserversConfig::default();
        let mut broken = custom_rule("custom.broken");
        broken.warning = None;
        config.threshold.rules = vec![broken];
        match config.validate() {
            Err(ConfigError::Rule { observer, id, problem }) => {
                assert_eq!(observer, "threshold");
                assert_eq!(id, "custom.broken");
                assert_eq!(problem, RuleProblem::NoThreshold);
            }
            other => panic!("expected a rule error, got {other:?}"),
        }
    }

    #[test]
    fn duplicate_custom_ids_are_rejected() {
        let mut config = ObserversConfig::default();
        config.threshold.rules = vec![custom_rule("dup"), custom_rule("dup")];
        assert!(matches!(
            config.validate(),
            Err(ConfigError::DuplicateRule { observer: "threshold", .. })
        ));
    }

    #[test]
    fn a_disabled_section_is_not_validated() {
        let mut config = ObserversConfig::default();
        let mut broken = custom_rule("custom.broken");
        broken.warning = None;
        config.threshold.rules = vec![broken];
        config.threshold.enabled = false;
        assert!(config.validate().is_ok());
    }

    #[test]
    fn the_configuration_parses_from_toml() {
        let config: ObserversConfig = toml::from_str(
            r#"
[threshold]
disable = ["cpu.iowait"]

[[threshold.rules]]
id = "custom.disk"
description = "Disk is busy"
metric = "disk.busy_percent"
domain = "storage"
comparison = "above"
warning = 80.0

[anomaly]
enabled = false

[[shift.rules]]
id = "cpu.level_shift"
description = "CPU level shifted"
metric = "cpu.usage_percent"
domain = "cpu"

[incidents]
cooldown = "5m"
"#,
        )
        .unwrap();
        assert!(config.validate().is_ok());
        assert!(!config.anomaly.enabled);
        assert_eq!(config.incidents.cooldown.as_secs(), 300);
        let names: Vec<String> =
            config.pipeline(Vec::new()).unwrap().stats().into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["threshold", "forecast", "shift"]);
    }

    #[test]
    fn unknown_sections_are_rejected() {
        let result: Result<ObserversConfig, _> = toml::from_str("[treshold]\nenabled = true\n");
        assert!(result.is_err());
    }
}
