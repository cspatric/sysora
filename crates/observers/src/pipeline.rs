use std::any::Any;
use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sysora_telemetry::{Sample, Timestamp};

use crate::calibration::{CalibrationReport, LearnedEntry};
use crate::{Finding, Observer, Output, Phase, Update};

const MAX_CONSECUTIVE_FAULTS: u32 = 3;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fault {
    pub observer: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObserverStats {
    pub name: String,
    pub runs: u64,
    pub findings: u64,
    pub faults: u64,
    #[serde(default)]
    pub evaluated: u64,
    #[serde(default)]
    pub insufficient: u64,
    #[serde(default)]
    pub unavailable: u64,
    pub last_duration_micros: u64,
    pub disabled: bool,
    pub last_fault: Option<String>,
}

#[derive(Debug, Default)]
pub struct PipelineOutput {
    pub findings: Vec<Finding>,
    pub samples: Vec<Sample>,
    pub faults: Vec<Fault>,
}

struct Slot {
    observer: Box<dyn Observer>,
    stats: ObserverStats,
    consecutive_panics: u32,
    open: BTreeMap<String, Finding>,
    paused: bool,
}

#[derive(Default)]
pub struct Pipeline {
    slots: Vec<Slot>,
}

impl std::fmt::Debug for Pipeline {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Pipeline").field("observers", &self.slots.len()).finish()
    }
}

impl Pipeline {
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with(mut self, observer: impl Observer + 'static) -> Self {
        self.push(Box::new(observer));
        self
    }

    pub fn push(&mut self, observer: Box<dyn Observer>) {
        let stats = ObserverStats {
            name: observer.name().to_owned(),
            runs: 0,
            findings: 0,
            faults: 0,
            evaluated: 0,
            insufficient: 0,
            unavailable: 0,
            last_duration_micros: 0,
            disabled: false,
            last_fault: None,
        };
        self.slots.push(Slot {
            observer,
            stats,
            consecutive_panics: 0,
            open: BTreeMap::new(),
            paused: false,
        });
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub fn stats(&self) -> Vec<ObserverStats> {
        self.slots.iter().map(|slot| slot.stats.clone()).collect()
    }

    pub fn calibration(&self) -> Vec<CalibrationReport> {
        self.slots.iter().flat_map(|slot| slot.observer.calibration()).collect()
    }

    pub fn learned(&self) -> Vec<LearnedEntry> {
        self.slots.iter().flat_map(|slot| slot.observer.learned()).collect()
    }

    pub fn set_paused(&mut self, name_prefix: &str, paused: bool) -> usize {
        let mut changed = 0;
        for slot in &mut self.slots {
            if slot.stats.name.starts_with(name_prefix) && slot.paused != paused {
                slot.paused = paused;
                changed += 1;
            }
        }
        changed
    }

    pub fn paused(&self) -> Vec<String> {
        self.slots.iter().filter(|slot| slot.paused).map(|slot| slot.stats.name.clone()).collect()
    }

    #[must_use]
    pub fn split_off(&mut self, index: usize) -> Self {
        Self { slots: self.slots.split_off(index.min(self.slots.len())) }
    }

    #[must_use]
    pub fn take_prefix(&mut self, name_prefix: &str) -> Self {
        let (taken, kept): (Vec<Slot>, Vec<Slot>) = std::mem::take(&mut self.slots)
            .into_iter()
            .partition(|slot| slot.stats.name.starts_with(name_prefix));
        self.slots = kept;
        Self { slots: taken }
    }

    pub fn append(&mut self, mut other: Self) {
        self.slots.append(&mut other.slots);
    }

    pub fn release_all(&mut self, at: Timestamp, why: &str) -> Vec<Finding> {
        let mut findings = Vec::new();
        for slot in &mut self.slots {
            slot.release(at, why, &mut findings);
        }
        findings
    }

    pub fn observe(&mut self, update: &Update<'_>) -> PipelineOutput {
        let mut result = PipelineOutput::default();
        for slot in &mut self.slots {
            if slot.stats.disabled {
                continue;
            }
            if slot.paused {
                slot.release(update.at, "observer paused", &mut result.findings);
                continue;
            }
            let started = Instant::now();
            let mut output = Output::new();
            let outcome =
                catch_unwind(AssertUnwindSafe(|| slot.observer.observe(update, &mut output)));
            slot.stats.runs += 1;
            slot.stats.last_duration_micros = micros(started.elapsed());
            match outcome {
                Ok(()) => slot.absorb(output, &mut result),
                Err(payload) => {
                    slot.panicked(&panic_message(payload.as_ref()), update.at, &mut result);
                }
            }
        }
        result
    }
}

impl Slot {
    fn absorb(&mut self, output: Output, result: &mut PipelineOutput) {
        self.consecutive_panics = 0;
        let outcomes = output.outcomes();
        self.stats.evaluated += outcomes.evaluated;
        self.stats.insufficient += outcomes.insufficient;
        self.stats.unavailable += outcomes.unavailable;
        let (findings, samples, faults) = output.into_parts();
        self.stats.findings += u64::try_from(findings.len()).unwrap_or(u64::MAX);
        for finding in findings {
            match finding.phase {
                Phase::Raised | Phase::Updated => {
                    self.open.insert(finding.id(), finding.clone());
                }
                Phase::Cleared => {
                    self.open.remove(&finding.id());
                }
            }
            result.findings.push(finding);
        }
        result.samples.extend(samples);
        for message in faults {
            self.record_fault(&message);
            result.faults.push(Fault { observer: self.stats.name.clone(), message });
        }
    }

    fn release(&mut self, at: Timestamp, why: &str, findings: &mut Vec<Finding>) {
        for (_, mut finding) in std::mem::take(&mut self.open) {
            finding.phase = Phase::Cleared;
            finding.at = at;
            finding.summary = format!("{}: {why}", finding.rule);
            findings.push(finding);
        }
    }

    fn panicked(&mut self, message: &str, at: Timestamp, result: &mut PipelineOutput) {
        self.record_fault(message);
        result
            .faults
            .push(Fault { observer: self.stats.name.clone(), message: message.to_owned() });
        self.consecutive_panics += 1;
        if self.consecutive_panics < MAX_CONSECUTIVE_FAULTS {
            return;
        }
        self.stats.disabled = true;
        for (_, mut finding) in std::mem::take(&mut self.open) {
            finding.phase = Phase::Cleared;
            finding.at = at;
            finding.summary = format!("{}: observer disabled after repeated faults", finding.rule);
            result.findings.push(finding);
        }
    }

    fn record_fault(&mut self, message: &str) {
        self.stats.faults += 1;
        self.stats.last_fault = Some(message.to_owned());
    }
}

fn micros(elapsed: Duration) -> u64 {
    u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX)
}

fn panic_message(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|message| (*message).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "the observer panicked".to_owned())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use sysora_telemetry::{Metric, Sample, SeriesKey, Timestamp, Unit};

    use super::Pipeline;
    use crate::testing::Harness;
    use crate::{Domain, Finding, Observer, Output, Phase, Severity, Subject, Update};

    struct Scripted {
        name: &'static str,
        script: Vec<Vec<Phase>>,
        round: usize,
    }

    impl Scripted {
        fn new(name: &'static str, script: Vec<Vec<Phase>>) -> Self {
            Self { name, script, round: 0 }
        }
    }

    impl Observer for Scripted {
        fn name(&self) -> &str {
            self.name
        }

        fn observe(&mut self, update: &Update<'_>, output: &mut Output) {
            for phase in self.script.get(self.round).into_iter().flatten() {
                output.finding(finding(self.name, *phase, update.at));
            }
            self.round += 1;
            let metric = Metric::gauge("scripted.round", Unit::Count);
            output.sample(Sample::new(&metric, 1.0, update.at));
        }
    }

    struct Exploding;

    impl Observer for Exploding {
        fn name(&self) -> &'static str {
            "exploding"
        }

        fn observe(&mut self, _update: &Update<'_>, _output: &mut Output) {
            panic!("boom");
        }
    }

    struct Complaining;

    impl Observer for Complaining {
        fn name(&self) -> &'static str {
            "complaining"
        }

        fn observe(&mut self, _update: &Update<'_>, output: &mut Output) {
            output.fault("something is off");
        }
    }

    fn finding(observer: &str, phase: Phase, at: Timestamp) -> Finding {
        Finding {
            at,
            observer: observer.to_owned(),
            rule: "rule".to_owned(),
            domain: Domain::Memory,
            severity: Severity::Warning,
            phase,
            subject: Subject::of(&SeriesKey::bare("a.b")),
            summary: "summary".to_owned(),
            evidence: BTreeMap::new(),
            windows: Vec::new(),
        }
    }

    fn run(pipeline: &mut Pipeline, harness: &Harness) -> super::PipelineOutput {
        pipeline.observe(&Update::new(harness.at, &[], &harness.store))
    }

    #[test]
    fn runs_observers_in_registration_order_and_merges_their_output() {
        let mut pipeline = Pipeline::new()
            .with(Scripted::new("first", vec![vec![Phase::Raised]]))
            .with(Scripted::new("second", vec![vec![Phase::Raised]]));
        let harness = Harness::new();
        let result = run(&mut pipeline, &harness);
        let order: Vec<&str> = result.findings.iter().map(|f| f.observer.as_str()).collect();
        assert_eq!(order, ["first", "second"]);
        assert_eq!(result.samples.len(), 2);
        assert_eq!(pipeline.len(), 2);
    }

    #[test]
    fn counts_runs_findings_and_timing_per_observer() {
        let mut pipeline = Pipeline::new().with(Scripted::new("only", vec![vec![Phase::Raised]]));
        let harness = Harness::new();
        run(&mut pipeline, &harness);
        run(&mut pipeline, &harness);
        let stats = pipeline.stats();
        assert_eq!(stats[0].name, "only");
        assert_eq!(stats[0].runs, 2);
        assert_eq!(stats[0].findings, 1);
        assert!(!stats[0].disabled);
    }

    #[test]
    fn a_panic_is_contained_and_reported() {
        let mut pipeline = Pipeline::new()
            .with(Exploding)
            .with(Scripted::new("healthy", vec![vec![Phase::Raised]]));
        let harness = Harness::new();
        let result = run(&mut pipeline, &harness);
        assert_eq!(result.faults.len(), 1);
        assert_eq!(result.faults[0].observer, "exploding");
        assert_eq!(result.faults[0].message, "boom");
        assert_eq!(result.findings.len(), 1);
        assert_eq!(pipeline.stats()[0].faults, 1);
    }

    #[test]
    fn repeated_panics_disable_the_observer_and_clear_what_it_had_open() {
        struct OpensThenExplodes {
            round: u32,
        }

        impl Observer for OpensThenExplodes {
            fn name(&self) -> &'static str {
                "flaky"
            }

            fn observe(&mut self, update: &Update<'_>, output: &mut Output) {
                self.round += 1;
                if self.round == 1 {
                    output.finding(finding("flaky", Phase::Raised, update.at));
                } else {
                    panic!("again");
                }
            }
        }

        let mut pipeline = Pipeline::new().with(OpensThenExplodes { round: 0 });
        let harness = Harness::new();
        run(&mut pipeline, &harness);
        run(&mut pipeline, &harness);
        run(&mut pipeline, &harness);
        let last = run(&mut pipeline, &harness);
        assert_eq!(last.findings.len(), 1);
        assert_eq!(last.findings[0].phase, Phase::Cleared);
        assert!(last.findings[0].summary.contains("disabled after repeated faults"));
        assert!(pipeline.stats()[0].disabled);

        let after = run(&mut pipeline, &harness);
        assert_eq!(after.faults, Vec::new());
        assert_eq!(pipeline.stats()[0].runs, 4);
    }

    #[test]
    fn a_successful_round_resets_the_panic_streak() {
        struct EveryOther {
            round: u32,
        }

        impl Observer for EveryOther {
            fn name(&self) -> &'static str {
                "every-other"
            }

            fn observe(&mut self, _update: &Update<'_>, _output: &mut Output) {
                self.round += 1;
                assert_eq!(self.round % 2, 0, "odd");
            }
        }

        let mut pipeline = Pipeline::new().with(EveryOther { round: 0 });
        let harness = Harness::new();
        for _ in 0..10 {
            run(&mut pipeline, &harness);
        }
        assert!(!pipeline.stats()[0].disabled);
        assert_eq!(pipeline.stats()[0].faults, 5);
    }

    #[test]
    fn soft_faults_are_reported_without_disabling() {
        let mut pipeline = Pipeline::new().with(Complaining);
        let harness = Harness::new();
        for _ in 0..5 {
            let result = run(&mut pipeline, &harness);
            assert_eq!(result.faults.len(), 1);
        }
        let stats = &pipeline.stats()[0];
        assert!(!stats.disabled);
        assert_eq!(stats.faults, 5);
        assert_eq!(stats.last_fault.as_deref(), Some("something is off"));
    }

    #[test]
    fn an_empty_pipeline_is_valid() {
        let mut pipeline = Pipeline::new();
        assert!(pipeline.is_empty());
        let result = run(&mut pipeline, &Harness::new());
        assert_eq!(result.findings, Vec::new());
    }

    #[test]
    fn a_paused_observer_does_not_run_and_the_others_do() {
        let mut pipeline = Pipeline::new()
            .with(Scripted::new("model:one", vec![vec![], vec![]]))
            .with(Scripted::new("threshold", vec![vec![], vec![]]));
        let harness = Harness::new();
        run(&mut pipeline, &harness);
        assert_eq!(pipeline.set_paused("model:", true), 1);
        let result = run(&mut pipeline, &harness);
        assert_eq!(result.samples.len(), 1);
        let runs: Vec<u64> = pipeline.stats().iter().map(|stats| stats.runs).collect();
        assert_eq!(runs, [1, 2]);
        assert_eq!(pipeline.paused(), ["model:one"]);
    }

    #[test]
    fn pausing_clears_what_the_observer_left_open_exactly_once() {
        let mut pipeline =
            Pipeline::new().with(Scripted::new("model:one", vec![vec![Phase::Raised]]));
        let harness = Harness::new();
        run(&mut pipeline, &harness);
        pipeline.set_paused("model:", true);
        let cleared = run(&mut pipeline, &harness);
        assert_eq!(cleared.findings.len(), 1);
        assert_eq!(cleared.findings[0].phase, Phase::Cleared);
        assert!(cleared.findings[0].summary.contains("paused"));
        assert_eq!(run(&mut pipeline, &harness).findings, Vec::new());
    }

    #[test]
    fn resuming_runs_the_observer_again_and_pausing_twice_changes_nothing() {
        let mut pipeline = Pipeline::new().with(Scripted::new("model:one", vec![vec![]; 4]));
        let harness = Harness::new();
        assert_eq!(pipeline.set_paused("model:", true), 1);
        assert_eq!(pipeline.set_paused("model:", true), 0);
        run(&mut pipeline, &harness);
        assert_eq!(pipeline.stats()[0].runs, 0);
        assert_eq!(pipeline.set_paused("model:", false), 1);
        run(&mut pipeline, &harness);
        assert_eq!(pipeline.stats()[0].runs, 1);
        assert_eq!(pipeline.paused(), Vec::<String>::new());
    }

    #[test]
    fn releasing_every_observer_clears_what_is_open_once_with_the_reason() {
        let mut pipeline = Pipeline::new()
            .with(Scripted::new("first", vec![vec![Phase::Raised]]))
            .with(Scripted::new("second", vec![vec![Phase::Raised]]));
        let harness = Harness::new();
        run(&mut pipeline, &harness);
        let released = pipeline.release_all(harness.at, "configuration reloaded");
        assert_eq!(released.len(), 2);
        assert!(released.iter().all(|finding| finding.phase == Phase::Cleared));
        assert!(released.iter().all(|finding| finding.summary == "rule: configuration reloaded"));
        assert_eq!(pipeline.release_all(harness.at, "again"), Vec::new());
    }

    #[test]
    fn the_tail_of_a_pipeline_can_be_moved_and_keeps_its_state() {
        let mut pipeline = Pipeline::new()
            .with(Scripted::new("configured", vec![vec![], vec![]]))
            .with(Scripted::new("custom", vec![vec![], vec![]]));
        let harness = Harness::new();
        run(&mut pipeline, &harness);
        let custom = pipeline.split_off(1);
        assert_eq!((pipeline.len(), custom.len()), (1, 1));
        let mut replacement = Pipeline::new().with(Scripted::new("replacement", vec![vec![]]));
        replacement.append(custom);
        let names: Vec<String> = replacement.stats().into_iter().map(|stats| stats.name).collect();
        assert_eq!(names, ["replacement", "custom"]);
        run(&mut replacement, &harness);
        let runs: Vec<u64> = replacement.stats().iter().map(|stats| stats.runs).collect();
        assert_eq!(runs, [1, 2]);
    }

    #[test]
    fn the_observers_of_a_prefix_can_be_taken_out_with_what_they_hold_open() {
        let mut pipeline = Pipeline::new()
            .with(Scripted::new("threshold", vec![vec![Phase::Raised]]))
            .with(Scripted::new("model:nano", vec![vec![Phase::Raised]]))
            .with(Scripted::new("zscore", vec![vec![Phase::Raised]]))
            .with(Scripted::new("model:deep", vec![vec![Phase::Raised]]));
        let harness = Harness::new();
        run(&mut pipeline, &harness);
        let mut models = pipeline.take_prefix("model:");
        let kept: Vec<String> = pipeline.stats().into_iter().map(|stats| stats.name).collect();
        let taken: Vec<String> = models.stats().into_iter().map(|stats| stats.name).collect();
        assert_eq!(kept, ["threshold", "zscore"]);
        assert_eq!(taken, ["model:nano", "model:deep"]);
        let released = models.release_all(harness.at, "pack reloaded");
        let observers: Vec<&str> =
            released.iter().map(|finding| finding.observer.as_str()).collect();
        assert_eq!(observers, ["model:nano", "model:deep"]);
        let still_open = pipeline.release_all(harness.at, "rules reloaded");
        let still: Vec<&str> = still_open.iter().map(|finding| finding.observer.as_str()).collect();
        assert_eq!(still, ["threshold", "zscore"]);
    }

    #[test]
    fn taking_a_prefix_that_matches_nothing_leaves_the_pipeline_whole() {
        let mut pipeline = Pipeline::new().with(Scripted::new("threshold", vec![vec![]]));
        assert!(pipeline.take_prefix("model:").is_empty());
        assert_eq!(pipeline.len(), 1);
    }

    #[test]
    fn splitting_beyond_the_end_moves_nothing() {
        let mut pipeline = Pipeline::new().with(Scripted::new("only", vec![vec![]]));
        assert!(pipeline.split_off(5).is_empty());
        assert_eq!(pipeline.len(), 1);
    }

    #[test]
    fn a_prefix_that_matches_nothing_pauses_nothing() {
        let mut pipeline = Pipeline::new().with(Scripted::new("threshold", vec![vec![]]));
        assert_eq!(pipeline.set_paused("model:", true), 0);
    }
}
