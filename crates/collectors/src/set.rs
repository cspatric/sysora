use std::fmt;
use std::panic::{self, AssertUnwindSafe};
use std::time::{Duration, Instant};

use serde::Serialize;
use sysora_telemetry::Sample;

use crate::{CollectContext, Collector};

const MAX_BACKOFF_EXPONENT: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CollectorHealth {
    Healthy,
    Degraded,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CollectorStatus {
    pub name: &'static str,
    pub health: CollectorHealth,
    pub runs: u64,
    pub failures: u64,
    pub consecutive_failures: u32,
    pub last_error: Option<String>,
    pub last_duration: Duration,
    pub last_samples: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectorFailure {
    pub collector: &'static str,
    pub message: String,
    pub unavailable: bool,
}

#[derive(Clone, Debug, Default)]
pub struct CollectionReport {
    pub samples: Vec<Sample>,
    pub failures: Vec<CollectorFailure>,
    pub skipped: usize,
    pub duration: Duration,
}

struct Entry {
    collector: Box<dyn Collector>,
    health: CollectorHealth,
    runs: u64,
    failures: u64,
    consecutive_failures: u32,
    skip_rounds: u32,
    succeeded_once: bool,
    last_error: Option<String>,
    last_duration: Duration,
    last_samples: usize,
}

impl Entry {
    fn new(collector: Box<dyn Collector>) -> Self {
        Self {
            collector,
            health: CollectorHealth::Healthy,
            runs: 0,
            failures: 0,
            consecutive_failures: 0,
            skip_rounds: 0,
            succeeded_once: false,
            last_error: None,
            last_duration: Duration::ZERO,
            last_samples: 0,
        }
    }

    fn run(&mut self, context: &CollectContext<'_>, report: &mut CollectionReport) {
        if self.skip_rounds > 0 {
            self.skip_rounds -= 1;
            report.skipped += 1;
            return;
        }
        let started = Instant::now();
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| self.collector.collect(context)));
        self.last_duration = started.elapsed();
        self.runs += 1;
        match outcome {
            Ok(Ok(samples)) => {
                self.succeed(samples.len());
                report.samples.extend(samples);
            }
            Ok(Err(error)) => {
                let failure = self.fail(error.to_string(), error.is_unavailable());
                report.failures.push(failure);
            }
            Err(_) => {
                let failure = self.fail("collector panicked".to_owned(), false);
                report.failures.push(failure);
            }
        }
    }

    fn succeed(&mut self, samples: usize) {
        self.succeeded_once = true;
        self.consecutive_failures = 0;
        self.skip_rounds = 0;
        self.health = CollectorHealth::Healthy;
        self.last_error = None;
        self.last_samples = samples;
    }

    fn fail(&mut self, message: String, unavailable: bool) -> CollectorFailure {
        self.failures += 1;
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        self.skip_rounds = backoff_rounds(self.consecutive_failures);
        self.health = if unavailable && !self.succeeded_once {
            CollectorHealth::Unavailable
        } else {
            CollectorHealth::Degraded
        };
        self.last_error = Some(message.clone());
        self.last_samples = 0;
        CollectorFailure { collector: self.collector.name(), message, unavailable }
    }

    fn status(&self) -> CollectorStatus {
        CollectorStatus {
            name: self.collector.name(),
            health: self.health,
            runs: self.runs,
            failures: self.failures,
            consecutive_failures: self.consecutive_failures,
            last_error: self.last_error.clone(),
            last_duration: self.last_duration,
            last_samples: self.last_samples,
        }
    }
}

fn backoff_rounds(consecutive_failures: u32) -> u32 {
    1 << consecutive_failures.saturating_sub(1).min(MAX_BACKOFF_EXPONENT)
}

#[derive(Default)]
pub struct CollectorSet {
    entries: Vec<Entry>,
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
        self.entries.push(Entry::new(collector));
    }

    pub fn collect(&mut self, context: &CollectContext<'_>) -> CollectionReport {
        let started = Instant::now();
        let mut report = CollectionReport::default();
        for entry in &mut self.entries {
            entry.run(context, &mut report);
        }
        report.duration = started.elapsed();
        report
    }

    pub fn status(&self) -> Vec<CollectorStatus> {
        self.entries.iter().map(Entry::status).collect()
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
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use sysora_host::HostPaths;
    use sysora_telemetry::{Sample, Timestamp};

    use super::{CollectorHealth, CollectorSet, backoff_rounds};
    use crate::metric::MEM_TOTAL_BYTES;
    use crate::{CollectContext, CollectError, Collector};

    #[derive(Clone, Copy)]
    enum Step {
        Samples(usize),
        Missing,
        Broken,
        Panic,
    }

    struct Scripted {
        name: &'static str,
        steps: VecDeque<Step>,
        fallback: Step,
        calls: Arc<AtomicUsize>,
    }

    impl Scripted {
        fn new(name: &'static str, steps: &[Step], fallback: Step) -> (Self, Arc<AtomicUsize>) {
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
            match self.steps.pop_front().unwrap_or(self.fallback) {
                Step::Samples(count) => {
                    Ok((0..count).map(|_| Sample::new(&MEM_TOTAL_BYTES, 1.0, context.at)).collect())
                }
                Step::Missing => Err(CollectError::Unsupported("source is gone".to_owned())),
                Step::Broken => Err(CollectError::parse(Path::new("/proc/x"), "bad line")),
                Step::Panic => panic!("collector bug"),
            }
        }
    }

    fn rounds(set: &mut CollectorSet, count: usize) -> usize {
        let paths = HostPaths::system();
        let context = CollectContext { paths: &paths, at: Timestamp::EPOCH };
        (0..count).map(|_| set.collect(&context).skipped).sum()
    }

    #[test]
    fn a_failing_collector_does_not_affect_the_others() {
        let (broken, _) = Scripted::new("broken", &[], Step::Broken);
        let (healthy, _) = Scripted::new("healthy", &[], Step::Samples(2));
        let mut set = CollectorSet::new().with(broken).with(healthy);
        let paths = HostPaths::system();
        let report = set.collect(&CollectContext { paths: &paths, at: Timestamp::EPOCH });
        assert_eq!(report.samples.len(), 2);
        assert_eq!(report.failures.len(), 1);
        assert_eq!(report.failures[0].collector, "broken");
        assert!(report.failures[0].message.contains("bad line"));
        assert!(!report.failures[0].unavailable);
    }

    #[test]
    fn backoff_grows_exponentially_and_is_capped() {
        let rounds: Vec<u32> = (1..=8).map(backoff_rounds).collect();
        assert_eq!(rounds, [1, 2, 4, 8, 16, 32, 32, 32]);
    }

    #[test]
    fn failing_collectors_are_retried_with_backoff() {
        let (broken, calls) = Scripted::new("broken", &[], Step::Broken);
        let mut set = CollectorSet::new().with(broken);
        let skipped = rounds(&mut set, 12);
        assert_eq!(calls.load(Ordering::SeqCst), 4);
        assert_eq!(skipped, 8);
    }

    #[test]
    fn success_resets_the_backoff() {
        let (flaky, calls) =
            Scripted::new("flaky", &[Step::Broken, Step::Samples(1)], Step::Samples(1));
        let mut set = CollectorSet::new().with(flaky);
        let skipped = rounds(&mut set, 4);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert_eq!(skipped, 1);
        assert_eq!(set.status()[0].consecutive_failures, 0);
    }

    #[test]
    fn never_working_missing_sources_are_unavailable() {
        let (gone, _) = Scripted::new("gone", &[], Step::Missing);
        let mut set = CollectorSet::new().with(gone);
        rounds(&mut set, 1);
        let status = &set.status()[0];
        assert_eq!(status.health, CollectorHealth::Unavailable);
        assert_eq!(status.last_error.as_deref(), Some("source is gone"));
    }

    #[test]
    fn a_source_that_worked_before_is_degraded_not_unavailable() {
        let (lost, _) = Scripted::new("lost", &[Step::Samples(1)], Step::Missing);
        let mut set = CollectorSet::new().with(lost);
        rounds(&mut set, 2);
        assert_eq!(set.status()[0].health, CollectorHealth::Degraded);
    }

    #[test]
    fn parse_failures_are_degraded() {
        let (broken, _) = Scripted::new("broken", &[], Step::Broken);
        let mut set = CollectorSet::new().with(broken);
        rounds(&mut set, 1);
        assert_eq!(set.status()[0].health, CollectorHealth::Degraded);
    }

    #[test]
    fn panics_are_reported_as_failures() {
        let (buggy, _) = Scripted::new("buggy", &[], Step::Panic);
        let (healthy, _) = Scripted::new("healthy", &[], Step::Samples(1));
        let mut set = CollectorSet::new().with(buggy).with(healthy);
        let paths = HostPaths::system();
        let report = set.collect(&CollectContext { paths: &paths, at: Timestamp::EPOCH });
        assert_eq!(report.samples.len(), 1);
        assert_eq!(report.failures[0].message, "collector panicked");
    }

    #[test]
    fn status_counts_runs_failures_and_samples() {
        let (mixed, _) = Scripted::new("mixed", &[Step::Samples(3), Step::Broken], Step::Missing);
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
    }

    #[test]
    fn the_debug_output_lists_collector_names() {
        let (first, _) = Scripted::new("first", &[], Step::Samples(0));
        let set = CollectorSet::new().with(first);
        assert_eq!(format!("{set:?}"), r#"["first"]"#);
    }

    #[test]
    fn statuses_serialize_with_snake_case_health() {
        let (gone, _) = Scripted::new("gone", &[], Step::Missing);
        let mut set = CollectorSet::new().with(gone);
        rounds(&mut set, 1);
        let json = serde_json::to_value(set.status()).unwrap();
        assert_eq!(json[0]["name"], "gone");
        assert_eq!(json[0]["health"], "unavailable");
    }
}
