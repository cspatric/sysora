use std::cell::{Cell, RefCell};
use std::mem;
use std::time::Duration;

use sysora_graph::Scan;
use sysora_host::HostPaths;
use sysora_telemetry::{
    CapabilityState, GapReason, Labels, Metric, Reason, Sample, SeriesKey, Timestamp,
};

use crate::{CollectError, HostEvent, Step};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    Signal { key: SeriesKey, state: CapabilityState, reason: Reason },
    Interrupt { key: SeriesKey, reason: GapReason },
    Degrade(Reason),
}

#[derive(Debug, Default)]
pub struct Notes {
    entries: RefCell<Vec<Note>>,
    capped: Cell<usize>,
}

impl Notes {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn signal(&self, metric: &Metric, labels: &Labels, state: CapabilityState, reason: Reason) {
        let key = SeriesKey::new(metric.shared_name(), labels.clone());
        self.entries.borrow_mut().push(Note::Signal { key, state, reason });
    }

    pub fn interrupt(&self, metric: &Metric, labels: &Labels, reason: GapReason) {
        let key = SeriesKey::new(metric.shared_name(), labels.clone());
        self.entries.borrow_mut().push(Note::Interrupt { key, reason });
    }

    pub fn degrade(&self, reason: Reason) {
        self.entries.borrow_mut().push(Note::Degrade(reason));
    }

    pub fn capped(&self, not_measured: usize) {
        self.capped.set(self.capped.get().saturating_add(not_measured));
    }

    pub fn take_capped(&self) -> usize {
        self.capped.replace(0)
    }

    pub fn is_empty(&self) -> bool {
        self.entries.borrow().is_empty()
    }

    pub fn take(&self) -> Vec<Note> {
        mem::take(&mut *self.entries.borrow_mut())
    }

    pub(crate) fn push(&self, note: Note) {
        self.entries.borrow_mut().push(note);
    }
}

#[derive(Debug, Default)]
struct Observations {
    scans: RefCell<Vec<Scan>>,
}

#[derive(Debug)]
pub struct CollectContext<'a> {
    pub paths: &'a HostPaths,
    pub at: Timestamp,
    pub elapsed: Duration,
    notes: Notes,
    observations: Observations,
}

impl<'a> CollectContext<'a> {
    pub fn new(paths: &'a HostPaths, at: Timestamp) -> Self {
        Self {
            paths,
            at,
            elapsed: Duration::ZERO,
            notes: Notes::new(),
            observations: Observations::default(),
        }
    }

    #[must_use]
    pub fn elapsed(mut self, elapsed: Duration) -> Self {
        self.elapsed = elapsed;
        self
    }

    pub fn notes(&self) -> &Notes {
        &self.notes
    }

    pub fn observe(&self, scan: Scan) {
        self.observations.scans.borrow_mut().push(scan);
    }

    pub fn take_scans(&self) -> Vec<Scan> {
        mem::take(&mut *self.observations.scans.borrow_mut())
    }

    pub fn settle<T>(&self, metric: &Metric, labels: &Labels, step: Step<T>) -> Option<T> {
        if step.is_reset() {
            self.notes.interrupt(metric, labels, GapReason::CounterReset);
        }
        step.value()
    }
}

pub trait Collector: Send {
    fn name(&self) -> &'static str;

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError>;

    fn take_events(&mut self) -> Vec<HostEvent> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sysora_host::HostPaths;
    use sysora_telemetry::{
        CapabilityState, GapReason, Labels, Metric, Reason, ReasonCode, SeriesKey, Timestamp, Unit,
    };

    use super::{CollectContext, Note, Notes};
    use crate::Step;

    const METRIC: Metric = Metric::gauge("pressure.full_avg10", Unit::Percent);

    #[test]
    fn notes_are_taken_once_in_the_order_they_were_written() {
        let notes = Notes::new();
        let labels = Labels::single("resource", "cpu");
        let reason = Reason::new(ReasonCode::UndefinedByKernel, "undefined");
        notes.signal(&METRIC, &labels, CapabilityState::Unsupported, reason.clone());
        notes.interrupt(&METRIC, &labels, GapReason::CounterReset);
        notes.degrade(Reason::new(ReasonCode::Limited, "capped"));
        assert!(!notes.is_empty());
        let taken = notes.take();
        let key = SeriesKey::new("pressure.full_avg10", labels);
        assert_eq!(
            taken,
            [
                Note::Signal { key: key.clone(), state: CapabilityState::Unsupported, reason },
                Note::Interrupt { key, reason: GapReason::CounterReset },
                Note::Degrade(Reason::new(ReasonCode::Limited, "capped")),
            ]
        );
        assert!(notes.is_empty());
        assert_eq!(notes.take(), []);
    }

    #[test]
    fn items_left_out_by_a_cap_are_counted_apart_from_the_notes_and_taken_once() {
        let notes = Notes::new();
        assert_eq!(notes.take_capped(), 0);
        notes.capped(3);
        notes.capped(2);
        assert!(notes.is_empty());
        assert_eq!(notes.take_capped(), 5);
        assert_eq!(notes.take_capped(), 0);
    }

    #[test]
    fn observed_scans_are_taken_once_in_the_order_they_were_made() {
        use sysora_graph::{CgroupScan, Completeness, Scan};
        let paths = HostPaths::system();
        let context = CollectContext::new(&paths, Timestamp::EPOCH);
        assert_eq!(context.take_scans().len(), 0);
        for second in [1, 2] {
            context.observe(Scan::Cgroups(CgroupScan {
                at: Timestamp::from_unix_millis(second * 1_000),
                completeness: Completeness::Complete,
                records: Vec::new(),
            }));
        }
        let taken = context.take_scans();
        assert_eq!(taken.len(), 2);
        assert_eq!(taken[0].at(), Timestamp::from_unix_millis(1_000));
        assert_eq!(taken[1].at(), Timestamp::from_unix_millis(2_000));
        assert_eq!(context.take_scans().len(), 0);
    }

    #[test]
    fn a_pushed_note_is_taken_like_any_other() {
        let notes = Notes::new();
        notes.push(Note::Degrade(Reason::new(ReasonCode::Limited, "capped")));
        assert_eq!(notes.take(), [Note::Degrade(Reason::new(ReasonCode::Limited, "capped"))]);
    }

    #[test]
    fn a_new_context_has_no_elapsed_time_and_no_notes() {
        let paths = HostPaths::system();
        let context = CollectContext::new(&paths, Timestamp::EPOCH);
        assert_eq!(context.elapsed, Duration::ZERO);
        assert!(context.notes().is_empty());
    }

    #[test]
    fn the_elapsed_time_can_be_set_for_one_read() {
        let paths = HostPaths::system();
        let context =
            CollectContext::new(&paths, Timestamp::EPOCH).elapsed(Duration::from_secs(42));
        assert_eq!(context.elapsed, Duration::from_secs(42));
    }

    #[test]
    fn settling_a_value_passes_it_through_without_a_note() {
        let paths = HostPaths::system();
        let context = CollectContext::new(&paths, Timestamp::EPOCH);
        let labels = Labels::new();
        assert_eq!(context.settle(&METRIC, &labels, Step::Value(3.5)), Some(3.5));
        assert_eq!(context.settle(&METRIC, &labels, Step::<f64>::Warming), None);
        assert_eq!(context.settle(&METRIC, &labels, Step::<f64>::Stalled), None);
        assert!(context.notes().is_empty());
    }

    #[test]
    fn settling_a_reset_notes_one_interruption_and_yields_nothing() {
        let paths = HostPaths::system();
        let context = CollectContext::new(&paths, Timestamp::EPOCH);
        let labels = Labels::single("interface", "eth0");
        assert_eq!(context.settle(&METRIC, &labels, Step::<f64>::Reset), None);
        assert_eq!(
            context.notes().take(),
            [Note::Interrupt {
                key: SeriesKey::new("pressure.full_avg10", labels),
                reason: GapReason::CounterReset
            }]
        );
    }
}
