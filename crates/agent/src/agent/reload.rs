use sysora_models::ModelEntry;
use sysora_observers::{Finding, LearnedEntry, Phase, Pipeline, Restored};
use sysora_telemetry::Timestamp;
use tracing::{info, warn};

use super::{Agent, declare_caps};
use crate::announce::reload_finding;
use crate::models::{self, MODEL_PREFIX, ModelSet};
use crate::planner::Planner;
use crate::reload::Differences;
use crate::{Config, ModelsStatus, Reload, ReloadOutcome, Sink, SinkConfig};

const NO_SOURCE: &str = "the agent was given no way to read its configuration again";
const REPLAY: &str = "an agent that replays a trace has no configuration to reload";
const RULES_RELOADED: &str = "the configuration was reloaded";
const PACK_RELOADED: &str = "the model pack was reloaded";

enum Swap {
    Everything,
    ModelsOnly,
}

enum Staged {
    Keep {
        models: ModelsStatus,
    },
    Replace {
        pipeline: Pipeline,
        swap: Swap,
        models: ModelsStatus,
        entries: Vec<ModelEntry>,
        restored: Restored,
    },
}

impl Agent {
    pub fn reload(&mut self, config: &Config, at: Timestamp) -> Reload {
        let reload = match self.apply_reload(config, at) {
            Ok(reload) => reload,
            Err(error) => Reload::rejected(at, error),
        };
        self.record_reload(&reload, at);
        reload
    }

    pub fn reload_from_source(&mut self, at: Timestamp) -> Reload {
        let loaded = match self.reloader.as_mut() {
            Some(source) => source(),
            None => Err(NO_SOURCE.to_owned()),
        };
        match loaded {
            Ok(config) => self.reload(&config, at),
            Err(error) => {
                let reload = Reload::rejected(at, error);
                self.record_reload(&reload, at);
                reload
            }
        }
    }

    fn apply_reload(&mut self, wanted: &Config, at: Timestamp) -> Result<Reload, String> {
        if self.replaying {
            return Err(REPLAY.to_owned());
        }
        wanted.validate().map_err(|error| error.to_string())?;
        let mut differences = Differences::between(&self.config, wanted);
        let set = self.stage_models(wanted)?;
        if set.entries != self.model_entries {
            differences.include("models");
        }
        let learned = self.pipeline.learned();
        let staged =
            Self::stage_observers(wanted, set, &differences, learned, self.config.agent.interval)?;
        let sinks = differences.changes("sinks") || differences.changes("flow");
        let staged_sinks = if sinks { Some(stage_sinks(wanted)?) } else { None };

        if let Some(staged) = staged_sinks {
            self.publisher
                .replace_front(self.configured_sinks, staged, &wanted.flow)
                .map_err(|error| format!("the sink threads could not start: {error}"))?;
            self.configured_sinks = wanted.sinks.len();
        }

        let replaced = matches!(staged, Staged::Replace { .. });
        let released = self.commit_observers(staged, wanted, at);
        self.config.schedule.clone_from(&wanted.schedule);
        self.config.budget.clone_from(&wanted.budget);
        self.config.flow.clone_from(&wanted.flow);
        self.config.sinks.clone_from(&wanted.sinks);
        self.config.observers.clone_from(&wanted.observers);
        self.config.models.clone_from(&wanted.models);
        declare_caps(&mut self.caps, &self.config);

        let interval = self.config.agent.interval;
        if differences.changes("schedule") {
            self.planner = Planner::new(self.collectors.sources(), &self.config.schedule, interval);
        }
        if differences.changes("schedule") || replaced {
            self.apply_level(self.governor.level());
        }
        if differences.changes("budget") || differences.changes("models") {
            let model_bytes = self.models.used_bytes();
            let change = self.governor.reconfigure(&self.config.budget, interval, model_bytes, at);
            if let Some(change) = change {
                self.announce(change, at);
            }
        }
        if !released.is_empty() {
            self.emit(at, released);
        }
        Ok(Self::outcome_of(at, &differences))
    }

    fn outcome_of(at: Timestamp, differences: &Differences) -> Reload {
        let applied: Vec<String> =
            differences.reloadable.iter().map(|section| (*section).to_owned()).collect();
        let outcome =
            if applied.is_empty() { ReloadOutcome::Unchanged } else { ReloadOutcome::Applied };
        Reload {
            at,
            outcome,
            applied,
            restart_required: differences
                .restart
                .iter()
                .map(|section| (*section).to_owned())
                .collect(),
            error: None,
        }
    }

    fn stage_models(&self, wanted: &Config) -> Result<ModelSet, String> {
        let set = models::load(&wanted.models, self.config.agent.interval, &wanted.trust);
        if let Some(reason) = self.refusal(&set.status) {
            return Err(format!("{reason}, so the models that run are kept"));
        }
        Ok(set)
    }

    fn refusal(&self, staged: &ModelsStatus) -> Option<String> {
        let ModelsStatus::Loaded(running) = &self.models else {
            return None;
        };
        if running.loaded.is_empty() {
            return None;
        }
        if let Some(reason) = staged.unusable() {
            return Some(reason);
        }
        let ModelsStatus::Loaded(summary) = staged else {
            return None;
        };
        summary.rejected.iter().find_map(|rejected| {
            running
                .loaded
                .iter()
                .any(|model| model.id == rejected.id)
                .then(|| format!("the model {} was rejected: {}", rejected.id, rejected.reason))
        })
    }

    fn stage_observers(
        wanted: &Config,
        set: ModelSet,
        differences: &Differences,
        learned: Vec<LearnedEntry>,
        interval: std::time::Duration,
    ) -> Result<Staged, String> {
        let rules = differences.changes("observers");
        if !rules && !differences.changes("models") {
            return Ok(Staged::Keep { models: set.status });
        }
        let policy = wanted.models.policy(interval, learned);
        let (pipeline, restored) = wanted
            .observers
            .pipeline_with(set.loaded, policy)
            .map_err(|error| error.to_string())?;
        let swap = if rules { Swap::Everything } else { Swap::ModelsOnly };
        Ok(Staged::Replace { pipeline, swap, models: set.status, entries: set.entries, restored })
    }

    fn commit_observers(&mut self, staged: Staged, wanted: &Config, at: Timestamp) -> Vec<Finding> {
        match staged {
            Staged::Keep { models } => {
                self.models = models;
                Vec::new()
            }
            Staged::Replace { pipeline, swap, models, entries, restored } => {
                self.learned.reconfigure(&wanted.models, self.replaying);
                self.learned.note(restored);
                if matches!(swap, Swap::Everything) {
                    self.incidents.reconfigure(wanted.observers.incidents.clone());
                }
                self.models = models;
                self.model_entries = entries;
                self.swap_observers(pipeline, &swap, at)
            }
        }
    }

    fn swap_observers(&mut self, mut fresh: Pipeline, swap: &Swap, at: Timestamp) -> Vec<Finding> {
        let custom = self.pipeline.split_off(self.configured_observers);
        let (mut retiring, incoming, why) = match swap {
            Swap::Everything => (std::mem::take(&mut self.pipeline), fresh, RULES_RELOADED),
            Swap::ModelsOnly => (
                self.pipeline.take_prefix(MODEL_PREFIX),
                fresh.take_prefix(MODEL_PREFIX),
                PACK_RELOADED,
            ),
        };
        self.retired.absorb(&retiring.stats());
        let released = retiring.release_all(at, why);
        self.pipeline.append(incoming);
        self.configured_observers = self.pipeline.len();
        self.pipeline.append(custom);
        self.retired.keep_models_of(&self.pipeline.stats());
        self.models_paused = false;
        self.models_seen.clear();
        released
    }

    fn record_reload(&mut self, reload: &Reload, at: Timestamp) {
        let rejected = reload.is_rejected();
        let phase = match (rejected, self.reload.failing) {
            (true, false) => Some(Phase::Raised),
            (true, true) => Some(Phase::Updated),
            (false, true) => Some(Phase::Cleared),
            (false, false) => None,
        };
        self.reload.failing = rejected;
        self.reload.status.attempts += 1;
        if rejected {
            self.reload.status.failures += 1;
        }
        self.reload.status.last = Some(reload.clone());
        log_reload(reload);
        if let Some(phase) = phase {
            let finding = reload_finding(phase, at, reload.error.as_deref());
            self.emit(at, vec![finding]);
        }
        self.write_status(at, true);
    }
}

fn stage_sinks(wanted: &Config) -> Result<Vec<Box<dyn Sink>>, String> {
    wanted
        .sinks
        .iter()
        .map(SinkConfig::build)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())
}

fn log_reload(reload: &Reload) {
    match (&reload.outcome, &reload.error) {
        (ReloadOutcome::Rejected, Some(error)) => {
            warn!(%error, "the configuration was not reloaded, the agent keeps running on the previous one");
        }
        (ReloadOutcome::Applied, _) => {
            info!(applied = ?reload.applied, "the configuration was reloaded");
        }
        _ => info!("the configuration holds nothing that a reload can change"),
    }
    if !reload.restart_required.is_empty() {
        warn!(sections = ?reload.restart_required, "these sections changed and need a restart to take effect");
    }
}
