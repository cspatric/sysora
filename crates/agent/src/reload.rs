use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sysora_observers::ObserverStats;
use sysora_telemetry::Timestamp;

use crate::Config;
use crate::models::MODEL_PREFIX;

pub const RELOADABLE_SECTIONS: [&str; 6] =
    ["schedule", "budget", "flow", "sinks", "observers", "models"];

pub const RESTART_SECTIONS: [&str; 13] = [
    "agent",
    "paths",
    "store",
    "collectors",
    "graph",
    "investigation",
    "status",
    "recorder",
    "hub",
    "logging",
    "privacy",
    "sampling",
    "trust",
];

#[cfg(test)]
const OMITTED_WHEN_DEFAULT: [&str; 1] = ["hub"];

pub type ReloadSource = Box<dyn FnMut() -> Result<Config, String> + Send>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReloadOutcome {
    Applied,
    Unchanged,
    Rejected,
}

impl ReloadOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::Unchanged => "unchanged",
            Self::Rejected => "rejected",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reload {
    pub at: Timestamp,
    pub outcome: ReloadOutcome,
    pub applied: Vec<String>,
    pub restart_required: Vec<String>,
    pub error: Option<String>,
}

impl Reload {
    pub(crate) fn rejected(at: Timestamp, error: impl Into<String>) -> Self {
        Self {
            at,
            outcome: ReloadOutcome::Rejected,
            applied: Vec::new(),
            restart_required: Vec::new(),
            error: Some(error.into()),
        }
    }

    pub fn is_rejected(&self) -> bool {
        self.outcome == ReloadOutcome::Rejected
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReloadStatus {
    pub attempts: u64,
    pub failures: u64,
    pub last: Option<Reload>,
}

#[derive(Debug, Default)]
pub(crate) struct ReloadState {
    pub(crate) status: ReloadStatus,
    pub(crate) failing: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Retired {
    faults: u64,
    inferences: BTreeMap<String, u64>,
}

impl Retired {
    pub(crate) fn absorb(&mut self, retiring: &[ObserverStats]) {
        for observer in retiring {
            self.faults = self.faults.saturating_add(observer.faults);
            if let Some(model) = observer.name.strip_prefix(MODEL_PREFIX) {
                let total = self.inferences.entry(model.to_owned()).or_default();
                *total = total.saturating_add(observer.evaluated);
            }
        }
    }

    pub(crate) fn keep_models_of(&mut self, running: &[ObserverStats]) {
        self.inferences.retain(|model, _| {
            running.iter().any(|observer| observer.name.strip_prefix(MODEL_PREFIX) == Some(model))
        });
    }

    pub(crate) const fn faults(&self) -> u64 {
        self.faults
    }

    pub(crate) fn inferences_of(&self, model: &str) -> u64 {
        self.inferences.get(model).copied().unwrap_or(0)
    }
}

pub(crate) struct Differences {
    pub(crate) reloadable: Vec<&'static str>,
    pub(crate) restart: Vec<&'static str>,
}

impl Differences {
    pub(crate) fn between(running: &Config, wanted: &Config) -> Self {
        let reloadable = [
            ("schedule", running.schedule != wanted.schedule),
            ("budget", running.budget != wanted.budget),
            ("flow", running.flow != wanted.flow),
            ("sinks", running.sinks != wanted.sinks),
            ("observers", running.observers != wanted.observers),
            ("models", running.models != wanted.models),
        ];
        let restart = [
            ("agent", running.agent != wanted.agent),
            ("paths", running.paths != wanted.paths),
            ("store", running.store != wanted.store),
            ("collectors", running.collectors != wanted.collectors),
            ("graph", running.graph != wanted.graph),
            ("investigation", running.investigation != wanted.investigation),
            ("status", running.status != wanted.status),
            ("recorder", running.recorder != wanted.recorder),
            ("hub", running.hub != wanted.hub),
            ("logging", running.logging != wanted.logging),
            ("privacy", running.privacy != wanted.privacy),
            ("sampling", running.sampling != wanted.sampling),
            ("trust", running.trust != wanted.trust),
        ];
        Self { reloadable: names(reloadable), restart: names(restart) }
    }

    pub(crate) fn changes(&self, section: &str) -> bool {
        self.reloadable.contains(&section)
    }

    pub(crate) fn include(&mut self, section: &'static str) {
        if self.changes(section) {
            return;
        }
        self.reloadable.push(section);
        self.reloadable
            .sort_by_key(|name| RELOADABLE_SECTIONS.iter().position(|known| known == name));
    }
}

fn names<const N: usize>(sections: [(&'static str, bool); N]) -> Vec<&'static str> {
    sections.into_iter().filter_map(|(name, changed)| changed.then_some(name)).collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::time::Duration;

    use sysora_observers::ObserverStats;

    use super::{
        Differences, OMITTED_WHEN_DEFAULT, RELOADABLE_SECTIONS, RESTART_SECTIONS, Reload,
        ReloadOutcome, Retired,
    };
    use crate::{Config, SinkConfig};

    fn stats(name: &str, faults: u64, evaluated: u64) -> ObserverStats {
        ObserverStats {
            name: name.to_owned(),
            runs: 0,
            findings: 0,
            faults,
            evaluated,
            insufficient: 0,
            unavailable: 0,
            last_duration_micros: 0,
            disabled: false,
            last_fault: None,
        }
    }

    #[test]
    fn every_section_of_the_configuration_is_classified_as_reloadable_or_needing_a_restart() {
        let printed = Config::default().to_toml().unwrap();
        let table: toml::Table = toml::from_str(&printed).unwrap();
        let sections: BTreeSet<&str> =
            table.keys().map(String::as_str).chain(OMITTED_WHEN_DEFAULT).collect();
        let classified: BTreeSet<&str> =
            RELOADABLE_SECTIONS.into_iter().chain(RESTART_SECTIONS).collect();
        assert_eq!(sections, classified);
        assert_eq!(RELOADABLE_SECTIONS.len() + RESTART_SECTIONS.len(), classified.len());
    }

    #[test]
    fn identical_configurations_differ_in_nothing() {
        let differences = Differences::between(&Config::default(), &Config::default());
        assert_eq!(differences.reloadable, Vec::<&str>::new());
        assert_eq!(differences.restart, Vec::<&str>::new());
    }

    #[test]
    fn a_change_is_attributed_to_the_section_that_holds_it() {
        let mut wanted = Config::default();
        wanted.budget.cpu_percent = 2.0;
        wanted.sinks = vec![SinkConfig::Stdout {}, SinkConfig::Stdout {}];
        wanted.agent.interval = Duration::from_secs(30);
        wanted.store.max_series = 10;
        let differences = Differences::between(&Config::default(), &wanted);
        assert_eq!(differences.reloadable, ["budget", "sinks"]);
        assert_eq!(differences.restart, ["agent", "store"]);
        assert!(differences.changes("budget"));
        assert!(!differences.changes("schedule"));
    }

    #[test]
    fn a_section_that_changed_by_other_means_joins_the_list_in_its_place() {
        let mut wanted = Config::default();
        wanted.flow.sink_queue_records = 8;
        let mut differences = Differences::between(&Config::default(), &wanted);
        assert_eq!(differences.reloadable, ["flow"]);
        differences.include("budget");
        differences.include("models");
        differences.include("flow");
        assert_eq!(differences.reloadable, ["budget", "flow", "models"]);
    }

    #[test]
    fn retired_observers_keep_the_counters_of_the_agent_from_going_back() {
        let mut retired = Retired::default();
        retired.absorb(&[
            stats("threshold", 2, 0),
            stats("model:nano", 1, 40),
            stats("model:deep", 0, 7),
        ]);
        retired.absorb(&[stats("model:nano", 0, 10)]);
        assert_eq!(retired.faults(), 3);
        assert_eq!(retired.inferences_of("nano"), 50);
        assert_eq!(retired.inferences_of("deep"), 7);
        assert_eq!(retired.inferences_of("threshold"), 0);
    }

    #[test]
    fn counts_of_models_that_no_longer_run_are_dropped() {
        let mut retired = Retired::default();
        retired.absorb(&[stats("model:nano", 0, 40), stats("model:deep", 0, 7)]);
        retired.keep_models_of(&[stats("threshold", 0, 0), stats("model:deep", 0, 0)]);
        assert_eq!(retired.inferences_of("nano"), 0);
        assert_eq!(retired.inferences_of("deep"), 7);
    }

    #[test]
    fn a_rejection_carries_its_reason_and_nothing_applied() {
        let reload = Reload::rejected(sysora_telemetry::Timestamp::from_unix_millis(5), "bad key");
        assert!(reload.is_rejected());
        assert_eq!(reload.outcome.as_str(), "rejected");
        assert_eq!(reload.error.as_deref(), Some("bad key"));
        assert_eq!(reload.applied, Vec::<String>::new());
        assert_ne!(reload.outcome, ReloadOutcome::Applied);
    }
}
