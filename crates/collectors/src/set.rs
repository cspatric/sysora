use std::collections::BTreeSet;
use std::fmt;
use std::mem;
use std::panic::{self, AssertUnwindSafe};
use std::time::{Duration, Instant};

use serde::Serialize;
use sysora_graph::Scan;
use sysora_host::HostPaths;
use sysora_telemetry::{
    Capabilities, CapabilityState, Change, GapReason, Reason, ReasonCode, Sample, SeriesKey,
    Timestamp,
};

use crate::context::Note;
use crate::{
    CollectContext, CollectError, Collector, CollectorKind, CostClass, HostEvent, Pause,
    PausedSource, SourcePlan, SourceRun,
};

const MAX_BACKOFF_EXPONENT: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CollectorHealth {
    Healthy,
    Degraded,
    Unavailable,
}

impl From<CapabilityState> for CollectorHealth {
    fn from(state: CapabilityState) -> Self {
        match state {
            CapabilityState::Available => Self::Healthy,
            CapabilityState::Degraded | CapabilityState::Stuck => Self::Degraded,
            CapabilityState::Unsupported | CapabilityState::Denied | CapabilityState::Disabled => {
                Self::Unavailable
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CollectorStatus {
    pub name: &'static str,
    pub health: CollectorHealth,
    pub capability: CapabilityState,
    pub reason: Option<Reason>,
    pub runs: u64,
    pub failures: u64,
    pub consecutive_failures: u32,
    pub last_error: Option<String>,
    pub last_duration: Duration,
    pub last_samples: usize,
    pub class: CostClass,
    pub every: u32,
    pub pause: Option<Pause>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectorFailure {
    pub collector: &'static str,
    pub message: String,
    pub unavailable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CappedSource {
    pub collector: &'static str,
    pub not_measured: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Discontinuity {
    pub key: SeriesKey,
    pub reason: GapReason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapabilityChange {
    pub source: String,
    pub signal: Option<SeriesKey>,
    pub from: Option<CapabilityState>,
    pub state: CapabilityState,
    pub reason: Option<Reason>,
}

#[derive(Clone, Debug, Default)]
pub struct CollectionReport {
    pub samples: Vec<Sample>,
    pub failures: Vec<CollectorFailure>,
    pub discontinuities: Vec<Discontinuity>,
    pub changes: Vec<CapabilityChange>,
    pub events: Vec<HostEvent>,
    pub skipped: usize,
    pub not_due: usize,
    pub paused: Vec<PausedSource>,
    pub runs: Vec<SourceRun>,
    pub capped: Vec<CappedSource>,
    pub round: u64,
    pub duration: Duration,
    pub scans: Vec<Scan>,
}

struct Round<'a> {
    index: u64,
    paths: &'a HostPaths,
    at: Timestamp,
    elapsed: Duration,
    capabilities: &'a mut Capabilities,
    report: &'a mut CollectionReport,
}

impl Round<'_> {
    fn source(&mut self, name: &str, state: CapabilityState, reason: Option<Reason>) {
        let change = self.capabilities.set_source(name, state, reason.clone(), self.at);
        self.record(name, None, change, state, reason);
    }

    fn signal(
        &mut self,
        name: &str,
        key: SeriesKey,
        state: CapabilityState,
        reason: Option<Reason>,
    ) {
        let change =
            self.capabilities.set_signal(key.clone(), name, state, reason.clone(), self.at);
        self.record(name, Some(key), change, state, reason);
    }

    fn record(
        &mut self,
        source: &str,
        signal: Option<SeriesKey>,
        change: Change,
        state: CapabilityState,
        reason: Option<Reason>,
    ) {
        let from = match change {
            Change::Unchanged | Change::Refused => return,
            Change::Declared if state == CapabilityState::Available => return,
            Change::Declared => None,
            Change::Transition { from } => Some(from),
        };
        let source = source.to_owned();
        self.report.changes.push(CapabilityChange { source, signal, from, state, reason });
    }
}

struct Entry {
    collector: Box<dyn Collector>,
    class: CostClass,
    plan: SourcePlan,
    due_now: bool,
    runs: u64,
    failures: u64,
    consecutive_failures: u32,
    skip_rounds: u32,
    succeeded_once: bool,
    last_error: Option<String>,
    last_duration: Duration,
    last_samples: usize,
    noted: BTreeSet<SeriesKey>,
}

impl Entry {
    fn new(collector: Box<dyn Collector>, class: CostClass) -> Self {
        Self {
            collector,
            class,
            plan: SourcePlan::EVERY_ROUND,
            due_now: false,
            runs: 0,
            failures: 0,
            consecutive_failures: 0,
            skip_rounds: 0,
            succeeded_once: false,
            last_error: None,
            last_duration: Duration::ZERO,
            last_samples: 0,
            noted: BTreeSet::new(),
        }
    }

    fn run(&mut self, round: &mut Round<'_>) {
        let backing_off = self.skip_rounds > 0;
        self.skip_rounds = self.skip_rounds.saturating_sub(1);
        if let Some(pause) = self.plan.pause() {
            let collector = self.collector.name();
            round.report.paused.push(PausedSource { collector, pause: pause.clone() });
            return;
        }
        let requested = mem::take(&mut self.due_now);
        if !requested && !self.plan.is_due(round.index) {
            round.report.not_due += 1;
            return;
        }
        if backing_off {
            round.report.skipped += 1;
            return;
        }
        let context = CollectContext::new(round.paths, round.at).elapsed(round.elapsed);
        let started = Instant::now();
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
            let samples = self.collector.collect(&context)?;
            Ok::<_, CollectError>((samples, self.collector.take_events()))
        }));
        self.last_duration = started.elapsed();
        self.runs += 1;
        let (samples, failed) = match outcome {
            Ok(Ok((samples, events))) => {
                let count = samples.len();
                self.succeed(count);
                let not_measured = context.notes().take_capped();
                if not_measured > 0 {
                    let collector = self.collector.name();
                    round.report.capped.push(CappedSource { collector, not_measured });
                }
                self.reconcile(context.notes().take(), round);
                round.report.samples.extend(samples);
                round.report.events.extend(events);
                round.report.scans.extend(context.take_scans());
                (count, false)
            }
            Ok(Err(error)) => {
                let (state, code) = error.capability();
                self.fail(error.to_string(), state, code, error.is_unavailable(), round);
                (0, true)
            }
            Err(_) => {
                let message = "collector panicked".to_owned();
                self.fail(message, CapabilityState::Degraded, ReasonCode::Faulted, false, round);
                (0, true)
            }
        };
        let collector = self.collector.name();
        let duration = self.last_duration;
        round.report.runs.push(SourceRun { collector, samples, duration, failed });
    }

    fn succeed(&mut self, samples: usize) {
        self.succeeded_once = true;
        self.consecutive_failures = 0;
        self.skip_rounds = 0;
        self.last_error = None;
        self.last_samples = samples;
    }

    fn reconcile(&mut self, notes: Vec<Note>, round: &mut Round<'_>) {
        let name = self.collector.name();
        let mut current = BTreeSet::new();
        let mut degraded = None;
        for note in notes {
            match note {
                Note::Signal { key, state, reason } => {
                    round.signal(name, key.clone(), state, Some(reason));
                    current.insert(key);
                }
                Note::Interrupt { key, reason } => {
                    round.report.discontinuities.push(Discontinuity { key, reason });
                }
                Note::Degrade(reason) => {
                    degraded.get_or_insert(reason);
                }
            }
        }
        let previous = mem::replace(&mut self.noted, current);
        for key in previous.difference(&self.noted) {
            round.signal(name, key.clone(), CapabilityState::Available, None);
        }
        match degraded {
            Some(reason) => round.source(name, CapabilityState::Degraded, Some(reason)),
            None => round.source(name, CapabilityState::Available, None),
        }
    }

    fn fail(
        &mut self,
        message: String,
        state: CapabilityState,
        code: ReasonCode,
        unavailable: bool,
        round: &mut Round<'_>,
    ) {
        let name = self.collector.name();
        self.failures += 1;
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        self.skip_rounds = backoff_rounds(self.consecutive_failures);
        self.last_error = Some(message.clone());
        self.last_samples = 0;
        let lost = matches!(state, CapabilityState::Unsupported | CapabilityState::Denied);
        let state = if lost && self.succeeded_once { CapabilityState::Degraded } else { state };
        round.source(name, state, Some(Reason::new(code, message.clone())));
        round.report.failures.push(CollectorFailure { collector: name, message, unavailable });
    }

    fn status(&self, capabilities: &Capabilities) -> CollectorStatus {
        let name = self.collector.name();
        let (state, reason) =
            capabilities.source(name).map_or((CapabilityState::Available, None), |status| {
                (status.state, status.reason.clone())
            });
        CollectorStatus {
            name,
            health: state.into(),
            capability: state,
            reason,
            runs: self.runs,
            failures: self.failures,
            consecutive_failures: self.consecutive_failures,
            last_error: self.last_error.clone(),
            last_duration: self.last_duration,
            last_samples: self.last_samples,
            class: self.class,
            every: self.plan.rounds(),
            pause: self.plan.pause().cloned(),
        }
    }
}

fn backoff_rounds(consecutive_failures: u32) -> u32 {
    1 << consecutive_failures.saturating_sub(1).min(MAX_BACKOFF_EXPONENT)
}

pub struct CollectorSet {
    entries: Vec<Entry>,
    capabilities: Capabilities,
    origin: Instant,
    round: u64,
}

impl Default for CollectorSet {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            capabilities: Capabilities::default(),
            origin: Instant::now(),
            round: 0,
        }
    }
}

impl fmt::Debug for CollectorSet {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_list()
            .entries(self.entries.iter().map(|entry| entry.collector.name()))
            .finish()
    }
}

impl CollectorSet {
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with(mut self, collector: impl Collector + 'static) -> Self {
        self.push(Box::new(collector));
        self
    }

    pub fn push(&mut self, collector: Box<dyn Collector>) {
        let class =
            CollectorKind::from_name(collector.name()).map_or(CostClass::C1, CollectorKind::cost);
        self.entries.push(Entry::new(collector, class));
    }

    pub fn push_classified(&mut self, collector: Box<dyn Collector>, class: CostClass) {
        self.entries.push(Entry::new(collector, class));
    }

    pub fn schedule(&mut self, name: &str, plan: SourcePlan) -> bool {
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.collector.name() == name)
        else {
            return false;
        };
        if entry.plan.is_paused() && !plan.is_paused() {
            entry.due_now = true;
        }
        entry.plan = plan;
        true
    }

    pub fn request(&mut self, name: &str) -> bool {
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.collector.name() == name)
        else {
            return false;
        };
        entry.due_now = true;
        true
    }

    pub fn sources(&self) -> impl Iterator<Item = (&'static str, CostClass)> + '_ {
        self.entries.iter().map(|entry| (entry.collector.name(), entry.class))
    }

    pub fn round(&self) -> u64 {
        self.round
    }

    pub fn declare(&mut self, source: &str, state: CapabilityState, reason: Reason, at: Timestamp) {
        self.capabilities.set_source(source, state, Some(reason), at);
    }

    pub fn collect(&mut self, paths: &HostPaths, at: Timestamp) -> CollectionReport {
        let origin = self.origin;
        self.collect_on(paths, at, || origin.elapsed())
    }

    pub fn collect_with_elapsed(
        &mut self,
        paths: &HostPaths,
        at: Timestamp,
        elapsed: Duration,
    ) -> CollectionReport {
        self.collect_on(paths, at, || elapsed)
    }

    fn collect_on(
        &mut self,
        paths: &HostPaths,
        at: Timestamp,
        clock: impl Fn() -> Duration,
    ) -> CollectionReport {
        let started = Instant::now();
        let index = self.round;
        self.round = self.round.saturating_add(1);
        let mut report = CollectionReport { round: index, ..CollectionReport::default() };
        let mut round = Round {
            index,
            paths,
            at,
            elapsed: Duration::ZERO,
            capabilities: &mut self.capabilities,
            report: &mut report,
        };
        for entry in &mut self.entries {
            round.elapsed = clock();
            entry.run(&mut round);
        }
        report.duration = started.elapsed();
        report
    }

    pub fn status(&self) -> Vec<CollectorStatus> {
        self.entries.iter().map(|entry| entry.status(&self.capabilities)).collect()
    }

    pub fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::io;
    use std::mem;
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use sysora_host::HostPaths;
    use sysora_telemetry::{
        CapabilityState, GapReason, Labels, Reason, ReasonCode, Sample, SeriesKey, Timestamp,
    };

    use super::{CappedSource, CollectorHealth, CollectorSet, backoff_rounds};
    use crate::kernel_log::{AllocationFailure, Evidence, KernelEvent, KernelEventKind};
    use crate::metric::{MEM_TOTAL_BYTES, PRESSURE_FULL_AVG10};
    use crate::{CollectContext, CollectError, Collector, CostClass, HostEvent, Pause, SourcePlan};

    #[derive(Clone, Copy)]
    enum Action {
        Samples(usize),
        Missing,
        Broken,
        Denied,
        Hung,
        Panic,
    }

    struct Scripted {
        name: &'static str,
        steps: VecDeque<Action>,
        fallback: Action,
        calls: Arc<AtomicUsize>,
    }

    impl Scripted {
        fn new(name: &'static str, steps: &[Action], fallback: Action) -> (Self, Arc<AtomicUsize>) {
            let calls = Arc::new(AtomicUsize::new(0));
            let collector = Self {
                name,
                steps: steps.iter().copied().collect(),
                fallback,
                calls: Arc::clone(&calls),
            };
            (collector, calls)
        }
    }

    impl Collector for Scripted {
        fn name(&self) -> &'static str {
            self.name
        }

        fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let path = Path::new("/proc/x");
            match self.steps.pop_front().unwrap_or(self.fallback) {
                Action::Samples(count) => {
                    Ok((0..count).map(|_| Sample::new(&MEM_TOTAL_BYTES, 1.0, context.at)).collect())
                }
                Action::Missing => Err(CollectError::Unsupported("source is gone".to_owned())),
                Action::Broken => Err(CollectError::parse(path, "bad line")),
                Action::Denied => {
                    Err(CollectError::read(path, io::Error::from(io::ErrorKind::PermissionDenied)))
                }
                Action::Hung => {
                    Err(CollectError::read(path, io::Error::from(io::ErrorKind::TimedOut)))
                }
                Action::Panic => panic!("collector bug"),
            }
        }
    }

    type Program = Box<dyn FnMut(&CollectContext<'_>) -> Result<Vec<Sample>, CollectError> + Send>;

    struct Programmed {
        name: &'static str,
        program: Program,
    }

    impl Programmed {
        fn new(
            name: &'static str,
            program: impl FnMut(&CollectContext<'_>) -> Result<Vec<Sample>, CollectError>
            + Send
            + 'static,
        ) -> Self {
            Self { name, program: Box::new(program) }
        }
    }

    impl Collector for Programmed {
        fn name(&self) -> &'static str {
            self.name
        }

        fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
            (self.program)(context)
        }
    }

    struct Emitting {
        fail_rounds: usize,
        pending: Vec<HostEvent>,
    }

    impl Emitting {
        fn new(fail_rounds: usize, pending: usize) -> Self {
            let pending = (0..pending).map(|order| event(u32::try_from(order).unwrap())).collect();
            Self { fail_rounds, pending }
        }
    }

    impl Collector for Emitting {
        fn name(&self) -> &'static str {
            "emitting"
        }

        fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
            if self.fail_rounds > 0 {
                self.fail_rounds -= 1;
                return Err(CollectError::Unsupported("not now".to_owned()));
            }
            Ok(vec![Sample::new(&MEM_TOTAL_BYTES, 1.0, context.at)])
        }

        fn take_events(&mut self) -> Vec<HostEvent> {
            mem::take(&mut self.pending)
        }
    }

    fn event(order: u32) -> HostEvent {
        HostEvent::Kernel(KernelEvent {
            at: Timestamp::EPOCH,
            evidence: Evidence {
                boot_id: "boot".to_owned(),
                sequence: u64::from(order),
                micros: 0,
            },
            kind: KernelEventKind::AllocationFailure(AllocationFailure {
                command: "app".to_owned(),
                order,
            }),
        })
    }

    fn run(set: &mut CollectorSet) -> super::CollectionReport {
        set.collect(&HostPaths::system(), Timestamp::EPOCH)
    }

    fn rounds(set: &mut CollectorSet, count: usize) -> usize {
        (0..count).map(|_| run(set).skipped).sum()
    }

    fn cpu_full() -> (Labels, SeriesKey) {
        let labels = Labels::single("resource", "cpu");
        let key = SeriesKey::new("pressure.full_avg10", labels.clone());
        (labels, key)
    }

    #[test]
    fn a_failing_collector_does_not_affect_the_others() {
        let (broken, _) = Scripted::new("broken", &[], Action::Broken);
        let (healthy, _) = Scripted::new("healthy", &[], Action::Samples(2));
        let mut set = CollectorSet::new().with(broken).with(healthy);
        let report = run(&mut set);
        assert_eq!(report.samples.len(), 2);
        assert_eq!(report.failures.len(), 1);
        assert_eq!(report.failures[0].collector, "broken");
        assert!(report.failures[0].message.contains("bad line"));
        assert!(!report.failures[0].unavailable);
    }

    #[test]
    fn a_collector_that_left_items_out_because_of_its_cap_is_listed_in_the_report() {
        let capped = Programmed::new("capped", |context| {
            context.notes().capped(3);
            Ok(vec![Sample::new(&MEM_TOTAL_BYTES, 1.0, context.at)])
        });
        let (quiet, _) = Scripted::new("quiet", &[], Action::Samples(1));
        let mut set = CollectorSet::new().with(capped).with(quiet);
        let report = run(&mut set);
        assert_eq!(report.capped, [CappedSource { collector: "capped", not_measured: 3 }]);
        assert_eq!(run(&mut set).capped.len(), 1);
    }

    #[test]
    fn a_failed_run_does_not_report_a_cap() {
        let failing = Programmed::new("failing", |context| {
            context.notes().capped(3);
            Err(CollectError::Unsupported("gone".to_owned()))
        });
        let mut set = CollectorSet::new().with(failing);
        assert_eq!(run(&mut set).capped, Vec::new());
    }

    #[test]
    fn events_taken_after_a_successful_collection_are_reported() {
        let mut set = CollectorSet::new().with(Emitting::new(0, 2));
        let first = run(&mut set);
        assert_eq!(first.events, [event(0), event(1)]);
        assert_eq!(run(&mut set).events, Vec::new());
    }

    #[test]
    fn a_collector_that_never_reports_events_adds_none() {
        let (healthy, _) = Scripted::new("healthy", &[], Action::Samples(1));
        let mut set = CollectorSet::new().with(healthy);
        assert_eq!(run(&mut set).events, Vec::new());
    }

    #[test]
    fn events_wait_for_the_next_successful_round_when_a_collection_fails() {
        let mut set = CollectorSet::new().with(Emitting::new(1, 1));
        let failed = run(&mut set);
        assert_eq!(failed.failures.len(), 1);
        assert_eq!(failed.events, Vec::new());
        let skipped = rounds(&mut set, 1);
        assert_eq!(skipped, 1);
        let recovered = run(&mut set);
        assert_eq!(recovered.events, [event(0)]);
    }

    #[test]
    fn backoff_grows_exponentially_and_is_capped() {
        let rounds: Vec<u32> = (1..=8).map(backoff_rounds).collect();
        assert_eq!(rounds, [1, 2, 4, 8, 16, 32, 32, 32]);
    }

    #[test]
    fn failing_collectors_are_retried_with_backoff() {
        let (broken, calls) = Scripted::new("broken", &[], Action::Broken);
        let mut set = CollectorSet::new().with(broken);
        let skipped = rounds(&mut set, 12);
        assert_eq!(calls.load(Ordering::SeqCst), 4);
        assert_eq!(skipped, 8);
    }

    #[test]
    fn success_resets_the_backoff() {
        let (flaky, calls) =
            Scripted::new("flaky", &[Action::Broken, Action::Samples(1)], Action::Samples(1));
        let mut set = CollectorSet::new().with(flaky);
        let skipped = rounds(&mut set, 4);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert_eq!(skipped, 1);
        assert_eq!(set.status()[0].consecutive_failures, 0);
    }

    #[test]
    fn never_working_missing_sources_are_unavailable_and_unsupported() {
        let (gone, _) = Scripted::new("gone", &[], Action::Missing);
        let mut set = CollectorSet::new().with(gone);
        rounds(&mut set, 1);
        let status = &set.status()[0];
        assert_eq!(status.health, CollectorHealth::Unavailable);
        assert_eq!(status.capability, CapabilityState::Unsupported);
        assert_eq!(status.last_error.as_deref(), Some("source is gone"));
        assert_eq!(status.reason.as_ref().map(|reason| reason.code), Some(ReasonCode::NotPresent));
    }

    #[test]
    fn a_source_that_worked_before_is_degraded_not_unavailable() {
        let (lost, _) = Scripted::new("lost", &[Action::Samples(1)], Action::Missing);
        let mut set = CollectorSet::new().with(lost);
        rounds(&mut set, 2);
        let status = &set.status()[0];
        assert_eq!(status.health, CollectorHealth::Degraded);
        assert_eq!(status.capability, CapabilityState::Degraded);
    }

    #[test]
    fn parse_failures_are_degraded_and_malformed() {
        let (broken, _) = Scripted::new("broken", &[], Action::Broken);
        let mut set = CollectorSet::new().with(broken);
        rounds(&mut set, 1);
        let status = &set.status()[0];
        assert_eq!(status.health, CollectorHealth::Degraded);
        assert_eq!(status.reason.as_ref().map(|reason| reason.code), Some(ReasonCode::Malformed));
    }

    #[test]
    fn denied_and_hung_reads_are_told_apart_from_missing_ones() {
        let (denied, _) = Scripted::new("denied", &[], Action::Denied);
        let (hung, _) = Scripted::new("hung", &[], Action::Hung);
        let mut set = CollectorSet::new().with(denied).with(hung);
        rounds(&mut set, 1);
        let states: Vec<CapabilityState> =
            set.status().iter().map(|status| status.capability).collect();
        assert_eq!(states, [CapabilityState::Denied, CapabilityState::Stuck]);
        assert_eq!(set.status()[0].health, CollectorHealth::Unavailable);
        assert_eq!(set.status()[1].health, CollectorHealth::Degraded);
    }

    #[test]
    fn panics_are_reported_as_faulted_failures() {
        let (buggy, _) = Scripted::new("buggy", &[], Action::Panic);
        let (healthy, _) = Scripted::new("healthy", &[], Action::Samples(1));
        let mut set = CollectorSet::new().with(buggy).with(healthy);
        let report = run(&mut set);
        assert_eq!(report.samples.len(), 1);
        assert_eq!(report.failures[0].message, "collector panicked");
        let reason = set.status()[0].reason.clone().unwrap();
        assert_eq!(reason.code, ReasonCode::Faulted);
    }

    #[test]
    fn status_counts_runs_failures_and_samples() {
        let (mixed, _) =
            Scripted::new("mixed", &[Action::Samples(3), Action::Broken], Action::Missing);
        let mut set = CollectorSet::new().with(mixed);
        rounds(&mut set, 2);
        let status = &set.status()[0];
        assert_eq!(status.name, "mixed");
        assert_eq!(status.runs, 2);
        assert_eq!(status.failures, 1);
        assert_eq!(status.consecutive_failures, 1);
        assert_eq!(status.last_samples, 0);
    }

    #[test]
    fn an_empty_set_reports_nothing() {
        let mut set = CollectorSet::new();
        assert!(set.is_empty());
        assert_eq!(rounds(&mut set, 1), 0);
        assert_eq!(set.len(), 0);
        assert_eq!(set.status(), Vec::new());
        assert!(set.capabilities().is_empty());
    }

    #[test]
    fn the_debug_output_lists_collector_names() {
        let (first, _) = Scripted::new("first", &[], Action::Samples(0));
        let set = CollectorSet::new().with(first);
        assert_eq!(format!("{set:?}"), r#"["first"]"#);
    }

    #[test]
    fn statuses_serialize_with_snake_case_health_and_capability() {
        let (gone, _) = Scripted::new("gone", &[], Action::Missing);
        let mut set = CollectorSet::new().with(gone);
        rounds(&mut set, 1);
        let json = serde_json::to_value(set.status()).unwrap();
        assert_eq!(json[0]["name"], "gone");
        assert_eq!(json[0]["health"], "unavailable");
        assert_eq!(json[0]["capability"], "unsupported");
        assert_eq!(json[0]["reason"]["code"], "not_present");
    }

    #[test]
    fn a_working_collector_is_available_without_being_announced() {
        let (healthy, _) = Scripted::new("healthy", &[], Action::Samples(1));
        let mut set = CollectorSet::new().with(healthy);
        let report = run(&mut set);
        assert_eq!(report.changes, []);
        let status = set.capabilities().source("healthy").unwrap();
        assert_eq!(status.state, CapabilityState::Available);
        assert_eq!(status.reason, None);
    }

    #[test]
    fn a_failure_and_the_recovery_are_reported_as_transitions() {
        let (flaky, _) = Scripted::new(
            "flaky",
            &[Action::Samples(1), Action::Denied, Action::Samples(1)],
            Action::Samples(1),
        );
        let mut set = CollectorSet::new().with(flaky);
        assert_eq!(run(&mut set).changes, []);
        let lost = run(&mut set);
        assert_eq!(lost.changes.len(), 1);
        assert_eq!(lost.changes[0].from, Some(CapabilityState::Available));
        assert_eq!(lost.changes[0].state, CapabilityState::Degraded);
        assert_eq!(rounds(&mut set, 1), 1);
        let back = run(&mut set);
        assert_eq!(back.changes.len(), 1);
        assert_eq!(back.changes[0].from, Some(CapabilityState::Degraded));
        assert_eq!(back.changes[0].state, CapabilityState::Available);
    }

    #[test]
    fn a_collector_that_never_worked_declares_its_state_once() {
        let (gone, _) = Scripted::new("gone", &[], Action::Missing);
        let mut set = CollectorSet::new().with(gone);
        let first = run(&mut set);
        assert_eq!(first.changes.len(), 1);
        assert_eq!(first.changes[0].from, None);
        assert_eq!(first.changes[0].state, CapabilityState::Unsupported);
        assert!(rounds(&mut set, 8) > 0);
        assert_eq!(run(&mut set).changes, []);
    }

    #[test]
    fn noted_signals_are_registered_and_released_when_they_are_no_longer_noted() {
        let (labels, key) = cpu_full();
        let rounds_run = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&rounds_run);
        let collector = Programmed::new("pressure", move |context| {
            if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                context.notes().signal(
                    &PRESSURE_FULL_AVG10,
                    &labels,
                    CapabilityState::Unsupported,
                    Reason::new(ReasonCode::UndefinedByKernel, "undefined for cpu"),
                );
            }
            Ok(Vec::new())
        });
        let mut set = CollectorSet::new().with(collector);
        let first = run(&mut set);
        assert_eq!(first.changes.len(), 1);
        assert_eq!(first.changes[0].signal.as_ref(), Some(&key));
        assert_eq!(set.capabilities().state_of(&key), CapabilityState::Unsupported);
        let second = run(&mut set);
        assert_eq!(second.changes.len(), 1);
        assert_eq!(second.changes[0].from, Some(CapabilityState::Unsupported));
        assert_eq!(second.changes[0].state, CapabilityState::Available);
        assert_eq!(set.capabilities().state_of(&key), CapabilityState::Available);
    }

    #[test]
    fn a_signal_noted_every_round_is_announced_only_once() {
        let (labels, key) = cpu_full();
        let collector = Programmed::new("pressure", move |context| {
            context.notes().signal(
                &PRESSURE_FULL_AVG10,
                &labels,
                CapabilityState::Unsupported,
                Reason::new(ReasonCode::UndefinedByKernel, "undefined for cpu"),
            );
            Ok(Vec::new())
        });
        let mut set = CollectorSet::new().with(collector);
        assert_eq!(run(&mut set).changes.len(), 1);
        assert_eq!(run(&mut set).changes, []);
        assert_eq!(run(&mut set).changes, []);
        assert_eq!(
            set.capabilities().signal(&key).map(|status| status.state).unwrap().as_str(),
            "unsupported"
        );
    }

    #[test]
    fn interruptions_are_passed_on_to_the_report() {
        let labels = Labels::single("interface", "eth0");
        let expected = SeriesKey::new("pressure.full_avg10", labels.clone());
        let collector = Programmed::new("network", move |context| {
            context.notes().interrupt(&PRESSURE_FULL_AVG10, &labels, GapReason::CounterReset);
            Ok(Vec::new())
        });
        let mut set = CollectorSet::new().with(collector);
        let report = run(&mut set);
        assert_eq!(report.discontinuities.len(), 1);
        assert_eq!(report.discontinuities[0].key, expected);
        assert_eq!(report.discontinuities[0].reason, GapReason::CounterReset);
        assert_eq!(run(&mut set).discontinuities.len(), 1);
    }

    #[test]
    fn a_degrade_note_marks_the_source_degraded_for_that_round_only() {
        let round = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&round);
        let collector = Programmed::new("filesystem", move |context| {
            if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                context
                    .notes()
                    .degrade(Reason::new(ReasonCode::Limited, "2 of 70 mounts were not measured"));
            }
            Ok(Vec::new())
        });
        let mut set = CollectorSet::new().with(collector);
        run(&mut set);
        let status = &set.status()[0];
        assert_eq!(status.capability, CapabilityState::Degraded);
        assert_eq!(status.reason.as_ref().map(|reason| reason.code), Some(ReasonCode::Limited));
        run(&mut set);
        assert_eq!(set.status()[0].capability, CapabilityState::Available);
    }

    #[test]
    fn notes_written_before_a_failure_are_not_applied() {
        let (labels, key) = cpu_full();
        let collector = Programmed::new("pressure", move |context| {
            context.notes().signal(
                &PRESSURE_FULL_AVG10,
                &labels,
                CapabilityState::Stuck,
                Reason::new(ReasonCode::DeadlineExceeded, "late"),
            );
            Err(CollectError::parse(Path::new("/proc/x"), "bad"))
        });
        let mut set = CollectorSet::new().with(collector);
        run(&mut set);
        assert_eq!(set.capabilities().state_of(&key), CapabilityState::Available);
    }

    #[test]
    fn each_collector_reads_the_monotonic_clock_at_its_own_turn() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let first_seen = Arc::clone(&seen);
        let second_seen = Arc::clone(&seen);
        let first = Programmed::new("first", move |context| {
            first_seen.lock().unwrap().push(context.elapsed);
            Ok(Vec::new())
        });
        let second = Programmed::new("second", move |context| {
            second_seen.lock().unwrap().push(context.elapsed);
            Ok(Vec::new())
        });
        let mut set = CollectorSet::new().with(first).with(second);
        let paths = HostPaths::system();
        set.collect_with_elapsed(&paths, Timestamp::EPOCH, Duration::from_secs(90));
        assert_eq!(*seen.lock().unwrap(), [Duration::from_secs(90), Duration::from_secs(90)]);
        seen.lock().unwrap().clear();
        set.collect(&paths, Timestamp::EPOCH);
        let measured = seen.lock().unwrap().clone();
        assert_eq!(measured.len(), 2);
        assert!(measured[0] <= measured[1]);
    }

    #[test]
    fn the_wall_clock_only_stamps_the_samples() {
        let (healthy, _) = Scripted::new("healthy", &[], Action::Samples(1));
        let mut set = CollectorSet::new().with(healthy);
        let at = Timestamp::from_unix_millis(5_000);
        let report = set.collect_with_elapsed(&HostPaths::system(), at, Duration::from_secs(1));
        assert_eq!(report.samples[0].at, at);
    }

    #[test]
    fn declared_sources_appear_in_the_registry_and_not_among_the_running_collectors() {
        let mut set = CollectorSet::new();
        set.declare(
            "cgroup",
            CapabilityState::Disabled,
            Reason::new(ReasonCode::DisabledByConfiguration, "not listed in collectors.enabled"),
            Timestamp::EPOCH,
        );
        assert_eq!(set.status(), []);
        let status = set.capabilities().source("cgroup").unwrap();
        assert_eq!(status.state, CapabilityState::Disabled);
    }

    #[test]
    fn a_set_without_a_plan_runs_every_collector_in_every_round() {
        let (first, first_calls) = Scripted::new("first", &[], Action::Samples(1));
        let (second, second_calls) = Scripted::new("second", &[], Action::Samples(2));
        let mut set = CollectorSet::new().with(first).with(second);
        for _ in 0..5 {
            let report = run(&mut set);
            assert_eq!(report.not_due, 0);
            assert_eq!(report.paused, []);
            let names: Vec<&str> = report.runs.iter().map(|run| run.collector).collect();
            assert_eq!(names, ["first", "second"]);
        }
        assert_eq!(first_calls.load(Ordering::SeqCst), 5);
        assert_eq!(second_calls.load(Ordering::SeqCst), 5);
    }

    #[test]
    fn a_source_runs_only_in_the_rounds_of_its_period() {
        let (slow, calls) = Scripted::new("slow", &[], Action::Samples(1));
        let mut set = CollectorSet::new().with(slow);
        assert!(set.schedule("slow", SourcePlan::every(3)));
        let ran: Vec<bool> = (0..9).map(|_| !run(&mut set).runs.is_empty()).collect();
        assert_eq!(ran, [true, false, false, true, false, false, true, false, false]);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn rounds_in_which_a_source_is_not_due_are_counted_and_not_called_skipped() {
        let (slow, _) = Scripted::new("slow", &[], Action::Samples(1));
        let mut set = CollectorSet::new().with(slow);
        set.schedule("slow", SourcePlan::every(2));
        let first = run(&mut set);
        let second = run(&mut set);
        assert_eq!((first.not_due, first.skipped), (0, 0));
        assert_eq!((second.not_due, second.skipped), (1, 0));
    }

    #[test]
    fn the_first_round_runs_every_source_whatever_its_period() {
        let (slow, calls) = Scripted::new("slow", &[], Action::Samples(1));
        let mut set = CollectorSet::new().with(slow);
        set.schedule("slow", SourcePlan::every(50));
        assert_eq!(run(&mut set).samples.len(), 1);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_paused_source_is_reported_in_every_round_and_never_run() {
        let (idle, calls) = Scripted::new("idle", &[], Action::Samples(1));
        let (busy, _) = Scripted::new("busy", &[], Action::Samples(1));
        let mut set = CollectorSet::new().with(idle).with(busy);
        set.schedule("idle", SourcePlan::paused(Pause::new("governor", "level minimal")));
        for _ in 0..3 {
            let report = run(&mut set);
            assert_eq!(report.samples.len(), 1);
            assert_eq!(report.paused.len(), 1);
            assert_eq!(report.paused[0].collector, "idle");
            assert_eq!(report.paused[0].pause, Pause::new("governor", "level minimal"));
            assert_eq!(report.skipped, 0);
            assert_eq!(report.not_due, 0);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let status = &set.status()[0];
        assert_eq!(status.pause, Some(Pause::new("governor", "level minimal")));
        assert_eq!(status.runs, 0);
        assert_eq!(set.status()[1].pause, None);
    }

    #[test]
    fn a_resumed_source_runs_in_the_next_round_and_does_not_wait_for_its_period() {
        let (slow, calls) = Scripted::new("slow", &[], Action::Samples(1));
        let mut set = CollectorSet::new().with(slow);
        set.schedule("slow", SourcePlan::every(10));
        run(&mut set);
        set.schedule("slow", SourcePlan::paused(Pause::new("governor", "level minimal")));
        run(&mut set);
        set.schedule("slow", SourcePlan::every(10));
        let report = run(&mut set);
        assert_eq!(report.round, 2);
        assert_eq!(report.runs.len(), 1);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(run(&mut set).runs.len(), 0);
    }

    #[test]
    fn the_back_off_of_a_failing_source_is_counted_in_rounds_and_not_in_runs() {
        let (broken, calls) = Scripted::new("broken", &[], Action::Broken);
        let mut set = CollectorSet::new().with(broken);
        set.schedule("broken", SourcePlan::every(4));
        let ran: Vec<bool> = (0..9).map(|_| !run(&mut set).runs.is_empty()).collect();
        assert_eq!(ran, [true, false, false, false, true, false, false, false, true]);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn a_request_runs_a_source_in_the_next_round_once() {
        let (slow, calls) = Scripted::new("slow", &[], Action::Samples(1));
        let mut set = CollectorSet::new().with(slow);
        set.schedule("slow", SourcePlan::every(10));
        run(&mut set);
        assert!(set.request("slow"));
        assert_eq!(run(&mut set).runs.len(), 1);
        assert_eq!(run(&mut set).runs.len(), 0);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_request_does_not_override_the_back_off_of_a_failing_source() {
        let (broken, calls) = Scripted::new("broken", &[], Action::Broken);
        let mut set = CollectorSet::new().with(broken);
        run(&mut set);
        assert!(set.request("broken"));
        let report = run(&mut set);
        assert_eq!(report.skipped, 1);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_request_does_not_override_a_pause() {
        let (idle, calls) = Scripted::new("idle", &[], Action::Samples(1));
        let mut set = CollectorSet::new().with(idle);
        set.schedule("idle", SourcePlan::paused(Pause::new("governor", "level safe")));
        set.request("idle");
        assert_eq!(run(&mut set).paused.len(), 1);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn plans_and_requests_for_unknown_sources_are_refused() {
        let mut set = CollectorSet::new();
        assert!(!set.schedule("nothing", SourcePlan::every(2)));
        assert!(!set.request("nothing"));
    }

    #[test]
    fn runs_list_the_samples_the_duration_and_the_failure_of_each_source_in_order() {
        let (good, _) = Scripted::new("good", &[], Action::Samples(3));
        let (bad, _) = Scripted::new("bad", &[], Action::Broken);
        let mut set = CollectorSet::new().with(good).with(bad);
        let report = run(&mut set);
        let runs: Vec<(&str, usize, bool)> =
            report.runs.iter().map(|run| (run.collector, run.samples, run.failed)).collect();
        assert_eq!(runs, [("good", 3, false), ("bad", 0, true)]);
    }

    #[test]
    fn the_round_counter_advances_with_every_collection() {
        let mut set = CollectorSet::new();
        assert_eq!(set.round(), 0);
        assert_eq!(run(&mut set).round, 0);
        assert_eq!(run(&mut set).round, 1);
        assert_eq!(set.round(), 2);
    }

    #[test]
    fn a_source_has_the_class_of_the_collector_kind_it_is_named_after() {
        let (memory, _) = Scripted::new("memory", &[], Action::Samples(0));
        let (cgroup, _) = Scripted::new("cgroup", &[], Action::Samples(0));
        let (custom, _) = Scripted::new("custom", &[], Action::Samples(0));
        let (heavy, _) = Scripted::new("heavy", &[], Action::Samples(0));
        let mut set = CollectorSet::new().with(memory).with(cgroup).with(custom);
        set.push_classified(Box::new(heavy), CostClass::C3);
        let classes: Vec<(&str, CostClass)> = set.sources().collect();
        assert_eq!(
            classes,
            [
                ("memory", CostClass::C0),
                ("cgroup", CostClass::C2),
                ("custom", CostClass::C1),
                ("heavy", CostClass::C3)
            ]
        );
        let statuses = set.status();
        assert_eq!(statuses[0].class, CostClass::C0);
        assert_eq!(statuses[3].class, CostClass::C3);
    }

    #[test]
    fn the_status_reports_the_period_of_a_source() {
        let (slow, _) = Scripted::new("slow", &[], Action::Samples(0));
        let mut set = CollectorSet::new().with(slow);
        assert_eq!(set.status()[0].every, 1);
        set.schedule("slow", SourcePlan::every(6));
        assert_eq!(set.status()[0].every, 6);
    }

    #[test]
    fn health_follows_the_capability_state() {
        let expected = [
            (CapabilityState::Available, CollectorHealth::Healthy),
            (CapabilityState::Degraded, CollectorHealth::Degraded),
            (CapabilityState::Stuck, CollectorHealth::Degraded),
            (CapabilityState::Unsupported, CollectorHealth::Unavailable),
            (CapabilityState::Denied, CollectorHealth::Unavailable),
            (CapabilityState::Disabled, CollectorHealth::Unavailable),
        ];
        for (state, health) in expected {
            assert_eq!(CollectorHealth::from(state), health, "{state}");
        }
    }
}
