use std::fmt;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sysora_telemetry::{Reason, ReasonCode, Sample, Timestamp};

use super::event::{Classifier, Evidence, KernelEvent, KernelEventKind};
use super::position;
use super::record::{MAX_RECORD_BYTES, parse};
use super::source::{Device, Opener, Source, Start};
use crate::buffer::SampleBuffer;
use crate::events::HostEvent;
use crate::optional_metric::{
    KERNEL_LOG_ALLOCATION_FAILURES_TOTAL, KERNEL_LOG_BLOCK_IO_ERRORS_TOTAL,
    KERNEL_LOG_DROPPED_TOTAL, KERNEL_LOG_EVENTS_UNREPORTED_TOTAL,
    KERNEL_LOG_FILESYSTEM_ERRORS_TOTAL, KERNEL_LOG_HARDWARE_ERRORS_TOTAL, KERNEL_LOG_LOCKUPS_TOTAL,
    KERNEL_LOG_MALFORMED_TOTAL, KERNEL_LOG_OOM_KILLS_TOTAL, KERNEL_LOG_RECORDS_TOTAL,
    KERNEL_LOG_SEGFAULTS_TOTAL,
};
use crate::parse::read_text;
use crate::{CollectContext, CollectError, Collector};

const DEFAULT_RECORDS_PER_ROUND: usize = 4_096;
const DEFAULT_EVENTS_PER_ROUND: usize = 64;
const MAX_RECORDS_PER_ROUND: usize = 65_536;
const MAX_EVENTS_PER_ROUND: usize = 1_024;
const SPARE_READS: usize = 16;
const UNKNOWN_BOOT: &str = "unknown";

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct KernelLogSettings {
    pub max_records_per_round: usize,
    pub max_events_per_round: usize,
    pub position_file: Option<PathBuf>,
}

impl Default for KernelLogSettings {
    fn default() -> Self {
        Self {
            max_records_per_round: DEFAULT_RECORDS_PER_ROUND,
            max_events_per_round: DEFAULT_EVENTS_PER_ROUND,
            position_file: None,
        }
    }
}

impl KernelLogSettings {
    pub fn validate(&self) -> Result<(), String> {
        match &self.position_file {
            Some(path) if !path.is_absolute() => {
                Err("position_file must be an absolute path".to_owned())
            }
            Some(path) if path.file_name().is_none() => {
                Err("position_file must name a file".to_owned())
            }
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Totals {
    records: u64,
    dropped: u64,
    malformed: u64,
    unreported: u64,
    oom_kills: u64,
    block_io_errors: u64,
    filesystem_errors: u64,
    hardware_errors: u64,
    segfaults: u64,
    lockups: u64,
    allocation_failures: u64,
}

impl Totals {
    fn count(&mut self, kind: &KernelEventKind) {
        let total = match kind {
            KernelEventKind::OomKill(_) => &mut self.oom_kills,
            KernelEventKind::BlockIoError(_) => &mut self.block_io_errors,
            KernelEventKind::FilesystemError(_) => &mut self.filesystem_errors,
            KernelEventKind::HardwareError(_) => &mut self.hardware_errors,
            KernelEventKind::Segfault(_) => &mut self.segfaults,
            KernelEventKind::Lockup(_) => &mut self.lockups,
            KernelEventKind::AllocationFailure(_) => &mut self.allocation_failures,
        };
        *total += 1;
    }
}

pub struct KernelLogCollector {
    settings: KernelLogSettings,
    opener: Box<dyn Opener>,
    source: Option<Box<dyn Source>>,
    boot_id: Option<String>,
    last_sequence: Option<u64>,
    saved_sequence: Option<u64>,
    restored: bool,
    classifier: Classifier,
    totals: Totals,
    events: Vec<KernelEvent>,
    buffer: Vec<u8>,
}

impl fmt::Debug for KernelLogCollector {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("KernelLogCollector")
            .field("settings", &self.settings)
            .field("attached", &self.source.is_some())
            .field("last_sequence", &self.last_sequence)
            .finish_non_exhaustive()
    }
}

impl KernelLogCollector {
    pub fn new(settings: KernelLogSettings) -> Self {
        Self::with_opener(settings, Box::<Device>::default())
    }

    pub(crate) fn with_opener(settings: KernelLogSettings, opener: Box<dyn Opener>) -> Self {
        Self {
            settings,
            opener,
            source: None,
            boot_id: None,
            last_sequence: None,
            saved_sequence: None,
            restored: false,
            classifier: Classifier::default(),
            totals: Totals::default(),
            events: Vec::new(),
            buffer: vec![0; MAX_RECORD_BYTES],
        }
    }

    fn boot_changed(&mut self, context: &CollectContext<'_>) {
        let current = read_text(&context.paths.proc_path("sys/kernel/random/boot_id"))
            .ok()
            .map(|text| text.trim().chars().take(64).collect::<String>())
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| UNKNOWN_BOOT.to_owned());
        if self.boot_id.as_deref().is_some_and(|known| known != current) {
            self.source = None;
            self.last_sequence = None;
            self.saved_sequence = None;
            self.classifier = Classifier::default();
        }
        self.boot_id = Some(current);
    }

    fn known_boot(&self) -> Option<&str> {
        self.boot_id.as_deref().filter(|boot| *boot != UNKNOWN_BOOT)
    }

    fn restore(&mut self) {
        if self.restored {
            return;
        }
        self.restored = true;
        let (Some(path), Some(boot)) = (&self.settings.position_file, self.known_boot()) else {
            return;
        };
        if let Some(sequence) = position::load(path, boot) {
            self.last_sequence = Some(sequence);
            self.saved_sequence = Some(sequence);
        }
    }

    fn persist(&mut self, context: &CollectContext<'_>) {
        let (Some(path), Some(boot), Some(sequence)) =
            (&self.settings.position_file, self.known_boot(), self.last_sequence)
        else {
            return;
        };
        if self.saved_sequence == Some(sequence) {
            return;
        }
        match position::store(path, boot, sequence) {
            Ok(()) => self.saved_sequence = Some(sequence),
            Err(error) => context.notes().degrade(Reason::new(
                ReasonCode::Faulted,
                format!("the position file {} could not be written: {error}", path.display()),
            )),
        }
    }

    fn attach(&mut self, path: &Path) -> Result<(), CollectError> {
        let start = if self.last_sequence.is_some() { Start::Beginning } else { Start::End };
        let source =
            self.opener.open(path, start).map_err(|error| CollectError::read(path, error))?;
        self.source = Some(source);
        Ok(())
    }

    fn drain(&mut self, path: &Path, at: Timestamp) -> Result<(), CollectError> {
        let Some(mut source) = self.source.take() else { return Ok(()) };
        let limit = self.settings.max_records_per_round.clamp(1, MAX_RECORDS_PER_ROUND);
        let mut records = 0;
        let mut reads = 0;
        while records < limit && reads < limit + SPARE_READS {
            reads += 1;
            match source.read_record(&mut self.buffer) {
                Ok(0) => break,
                Ok(length) => {
                    records += 1;
                    self.accept(length, at);
                }
                Err(error) => match error.kind() {
                    ErrorKind::WouldBlock => break,
                    ErrorKind::BrokenPipe | ErrorKind::Interrupted => {}
                    kind => {
                        if kind == ErrorKind::InvalidInput {
                            self.last_sequence = None;
                        }
                        return Err(CollectError::read(path, error));
                    }
                },
            }
        }
        self.source = Some(source);
        Ok(())
    }

    fn accept(&mut self, length: usize, at: Timestamp) {
        let Ok(record) = parse(&self.buffer[..length]) else {
            self.totals.malformed += 1;
            return;
        };
        if let Some(last) = self.last_sequence {
            if record.sequence <= last {
                return;
            }
            self.totals.dropped += record.sequence - last - 1;
        }
        self.last_sequence = Some(record.sequence);
        self.totals.records += 1;
        let Some(kind) = self.classifier.classify(&record) else { return };
        self.totals.count(&kind);
        let capacity = self.settings.max_events_per_round.clamp(1, MAX_EVENTS_PER_ROUND);
        if self.events.len() >= capacity {
            self.totals.unreported += 1;
            return;
        }
        let boot_id = self.boot_id.clone().unwrap_or_else(|| UNKNOWN_BOOT.to_owned());
        self.events.push(KernelEvent {
            at,
            evidence: Evidence { boot_id, sequence: record.sequence, micros: record.micros },
            kind,
        });
    }

    fn samples(&self, at: Timestamp) -> Vec<Sample> {
        let mut buffer = SampleBuffer::new(at);
        let totals = &self.totals;
        for (metric, value) in [
            (&KERNEL_LOG_RECORDS_TOTAL, totals.records),
            (&KERNEL_LOG_DROPPED_TOTAL, totals.dropped),
            (&KERNEL_LOG_MALFORMED_TOTAL, totals.malformed),
            (&KERNEL_LOG_EVENTS_UNREPORTED_TOTAL, totals.unreported),
            (&KERNEL_LOG_OOM_KILLS_TOTAL, totals.oom_kills),
            (&KERNEL_LOG_BLOCK_IO_ERRORS_TOTAL, totals.block_io_errors),
            (&KERNEL_LOG_FILESYSTEM_ERRORS_TOTAL, totals.filesystem_errors),
            (&KERNEL_LOG_HARDWARE_ERRORS_TOTAL, totals.hardware_errors),
            (&KERNEL_LOG_SEGFAULTS_TOTAL, totals.segfaults),
            (&KERNEL_LOG_LOCKUPS_TOTAL, totals.lockups),
            (&KERNEL_LOG_ALLOCATION_FAILURES_TOTAL, totals.allocation_failures),
        ] {
            buffer.count(metric, value);
        }
        buffer.finish()
    }
}

impl Collector for KernelLogCollector {
    fn name(&self) -> &'static str {
        "kernel-log"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        self.boot_changed(context);
        self.restore();
        let path = context.paths.host_path("/dev/kmsg");
        if self.source.is_none() {
            self.attach(&path)?;
        }
        self.drain(&path, context.at)?;
        self.persist(context);
        Ok(self.samples(context.at))
    }

    fn take_events(&mut self) -> Vec<HostEvent> {
        std::mem::take(&mut self.events).into_iter().map(HostEvent::Kernel).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::io::{self, ErrorKind};
    use std::path::Path;
    use std::sync::{Arc, Mutex, MutexGuard};

    use sysora_telemetry::{CapabilityState, ReasonCode, Sample};

    use super::{KernelLogCollector, KernelLogSettings, MAX_RECORDS_PER_ROUND};
    use crate::kernel_log::source::{Opener, Source, Start};
    use crate::kernel_log::{KernelEventKind, OomScope};
    use crate::testing::{FakeHost, has, value};
    use crate::{CollectError, Collector, HostEvent};

    const KILL: &str = "Out of memory: Killed process 4242 (worker) total-vm:1048576kB, anon-rss:524288kB, file-rss:1024kB, shmem-rss:16kB, UID:1000 pgtables:2048kB oom_score_adj:300";
    const SEGFAULT: &str =
        "app[77]: segfault at 0 ip 000055d0 sp 00007ffc error 4 in app[55d0+1000]";
    const BOOT: &str = "d0e5d6aa-0000-4000-8000-000000000001";

    #[derive(Default)]
    struct Device {
        opens: Vec<Start>,
        refuse: Option<ErrorKind>,
        reads: VecDeque<io::Result<Vec<u8>>>,
    }

    #[derive(Clone, Default)]
    struct Script(Arc<Mutex<Device>>);

    impl Script {
        fn device(&self) -> MutexGuard<'_, Device> {
            self.0.lock().unwrap()
        }

        fn record(&self, sequence: u64, message: &str) -> &Self {
            let line = format!("6,{sequence},{},-;{message}\n", sequence * 1_000);
            self.device().reads.push_back(Ok(line.into_bytes()));
            self
        }

        fn raw(&self, bytes: &[u8]) -> &Self {
            self.device().reads.push_back(Ok(bytes.to_vec()));
            self
        }

        fn fail(&self, kind: ErrorKind) -> &Self {
            self.device().reads.push_back(Err(io::Error::from(kind)));
            self
        }

        fn refuse(&self, kind: Option<ErrorKind>) {
            self.device().refuse = kind;
        }

        fn opens(&self) -> Vec<Start> {
            self.device().opens.clone()
        }

        fn unread(&self) -> usize {
            self.device().reads.len()
        }
    }

    impl Opener for Script {
        fn open(&self, _path: &Path, start: Start) -> io::Result<Box<dyn Source>> {
            let mut device = self.device();
            if let Some(kind) = device.refuse {
                return Err(io::Error::from(kind));
            }
            device.opens.push(start);
            Ok(Box::new(self.clone()))
        }
    }

    impl Source for Script {
        fn read_record(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            match self.device().reads.pop_front() {
                None => Err(io::Error::from(ErrorKind::WouldBlock)),
                Some(Err(error)) => Err(error),
                Some(Ok(bytes)) if bytes.len() > buffer.len() => {
                    Err(io::Error::from(ErrorKind::InvalidInput))
                }
                Some(Ok(bytes)) => {
                    buffer[..bytes.len()].copy_from_slice(&bytes);
                    Ok(bytes.len())
                }
            }
        }
    }

    fn setup(settings: KernelLogSettings) -> (KernelLogCollector, Script, FakeHost) {
        let script = Script::default();
        let host = FakeHost::new();
        host.proc("sys/kernel/random/boot_id", &format!("{BOOT}\n"));
        (KernelLogCollector::with_opener(settings, Box::new(script.clone())), script, host)
    }

    fn round(
        collector: &mut KernelLogCollector,
        host: &FakeHost,
        seconds: u64,
    ) -> Result<Vec<Sample>, CollectError> {
        collector.collect(&host.context(seconds))
    }

    fn counter(samples: &[Sample], name: &str) -> u64 {
        let found = value(samples, name);
        assert!(found >= 0.0 && found.fract() == 0.0, "{name} = {found}");
        format!("{found}").parse().unwrap()
    }

    fn kinds(events: &[HostEvent]) -> Vec<&'static str> {
        events.iter().map(HostEvent::kind).collect()
    }

    #[test]
    fn the_first_round_attaches_at_the_end_and_reports_every_counter_as_zero() {
        let (mut collector, script, host) = setup(KernelLogSettings::default());
        script.record(1, KILL);
        let samples = round(&mut collector, &host, 10).unwrap();
        assert_eq!(script.opens(), [Start::End]);
        assert_eq!(samples.len(), 11);
        assert!(samples.iter().all(|sample| sample.metric.name().starts_with("kernel.log_")));
        assert!(samples.iter().all(|sample| sample.metric.name().ends_with("_total")));
        assert_eq!(counter(&samples, "kernel.log_records_total"), 1);
        assert_eq!(counter(&samples, "kernel.log_oom_kills_total"), 1);
        assert_eq!(counter(&samples, "kernel.log_segfaults_total"), 0);
    }

    #[test]
    fn records_are_classified_counted_and_handed_over_once_with_their_evidence() {
        let (mut collector, script, host) = setup(KernelLogSettings::default());
        script.record(5, "ordinary message").record(6, KILL).record(7, SEGFAULT);
        let samples = round(&mut collector, &host, 10).unwrap();
        assert_eq!(counter(&samples, "kernel.log_records_total"), 3);
        assert_eq!(counter(&samples, "kernel.log_oom_kills_total"), 1);
        assert_eq!(counter(&samples, "kernel.log_segfaults_total"), 1);
        assert_eq!(counter(&samples, "kernel.log_dropped_total"), 0);
        let events = collector.take_events();
        assert_eq!(kinds(&events), ["oom_kill", "segfault"]);
        let HostEvent::Kernel(first) = &events[0] else { unreachable!() };
        assert_eq!(first.at, host.context(10).at);
        assert_eq!(first.evidence.boot_id, BOOT);
        assert_eq!(first.evidence.sequence, 6);
        assert_eq!(first.evidence.micros, 6_000);
        let KernelEventKind::OomKill(kill) = &first.kind else { panic!("not an oom kill") };
        assert_eq!(kill.process_id, 4242);
        assert_eq!(kill.scope, OomScope::System);
        assert_eq!(collector.take_events(), Vec::new());
    }

    #[test]
    fn counters_only_grow_across_rounds() {
        let (mut collector, script, host) = setup(KernelLogSettings::default());
        let mut last = 0;
        for (index, sequence) in [3_u64, 4, 5].into_iter().enumerate() {
            script.record(sequence, KILL);
            let samples = round(&mut collector, &host, 10 + index as u64).unwrap();
            let now = counter(&samples, "kernel.log_oom_kills_total");
            assert!(now > last);
            last = now;
        }
        assert_eq!(last, 3);
    }

    #[test]
    fn an_idle_device_costs_one_read_and_reports_unchanged_counters() {
        let (mut collector, script, host) = setup(KernelLogSettings::default());
        let first = round(&mut collector, &host, 10).unwrap();
        let second = round(&mut collector, &host, 20).unwrap();
        assert_eq!(first.len(), second.len());
        assert!(
            first
                .iter()
                .zip(&second)
                .all(|(before, after)| before.metric.name() == after.metric.name()
                    && before.value.to_bits() == after.value.to_bits())
        );
        assert_eq!(script.opens(), [Start::End]);
        assert_eq!(collector.take_events(), Vec::new());
    }

    #[test]
    fn a_gap_in_the_sequence_counts_the_records_the_kernel_dropped() {
        let (mut collector, script, host) = setup(KernelLogSettings::default());
        script.record(10, "a").record(15, "b").fail(ErrorKind::BrokenPipe).record(17, "c");
        let samples = round(&mut collector, &host, 10).unwrap();
        assert_eq!(counter(&samples, "kernel.log_records_total"), 3);
        assert_eq!(counter(&samples, "kernel.log_dropped_total"), 5);
    }

    #[test]
    fn an_overrun_does_not_stop_the_round_or_close_the_device() {
        let (mut collector, script, host) = setup(KernelLogSettings::default());
        script.fail(ErrorKind::BrokenPipe).record(40, KILL);
        let samples = round(&mut collector, &host, 10).unwrap();
        assert_eq!(counter(&samples, "kernel.log_oom_kills_total"), 1);
        round(&mut collector, &host, 20).unwrap();
        assert_eq!(script.opens(), [Start::End]);
    }

    #[test]
    fn a_round_reads_at_most_the_configured_records_and_continues_next_round() {
        let settings = KernelLogSettings { max_records_per_round: 3, ..Default::default() };
        let (mut collector, script, host) = setup(settings);
        for sequence in 0..10 {
            script.record(sequence, "x");
        }
        let first = round(&mut collector, &host, 10).unwrap();
        assert_eq!(counter(&first, "kernel.log_records_total"), 3);
        assert_eq!(script.unread(), 7);
        let second = round(&mut collector, &host, 20).unwrap();
        assert_eq!(counter(&second, "kernel.log_records_total"), 6);
    }

    #[test]
    fn interrupted_and_overrun_reads_cannot_keep_a_round_busy_forever() {
        let settings = KernelLogSettings { max_records_per_round: 2, ..Default::default() };
        let (mut collector, script, host) = setup(settings);
        for _ in 0..200 {
            script.fail(ErrorKind::Interrupted);
        }
        let samples = round(&mut collector, &host, 10).unwrap();
        assert_eq!(counter(&samples, "kernel.log_records_total"), 0);
        assert!(script.unread() >= 200 - 2 - super::SPARE_READS);
    }

    #[test]
    fn a_zero_limit_still_reads_one_record_and_a_huge_one_is_capped() {
        let settings = KernelLogSettings { max_records_per_round: 0, ..Default::default() };
        let (mut collector, script, host) = setup(settings);
        script.record(1, "a").record(2, "b");
        let samples = round(&mut collector, &host, 10).unwrap();
        assert_eq!(counter(&samples, "kernel.log_records_total"), 1);
        let settings =
            KernelLogSettings { max_records_per_round: usize::MAX, ..Default::default() };
        let (mut collector, script, host) = setup(settings);
        for sequence in 0..(MAX_RECORDS_PER_ROUND as u64 + 10) {
            script.record(sequence, "x");
        }
        let samples = round(&mut collector, &host, 10).unwrap();
        assert_eq!(counter(&samples, "kernel.log_records_total"), MAX_RECORDS_PER_ROUND as u64);
    }

    #[test]
    fn events_beyond_the_cap_are_counted_but_not_kept() {
        let settings = KernelLogSettings { max_events_per_round: 2, ..Default::default() };
        let (mut collector, script, host) = setup(settings);
        for sequence in 0..5 {
            script.record(sequence, SEGFAULT);
        }
        let samples = round(&mut collector, &host, 10).unwrap();
        assert_eq!(counter(&samples, "kernel.log_segfaults_total"), 5);
        assert_eq!(counter(&samples, "kernel.log_events_unreported_total"), 3);
        assert_eq!(collector.take_events().len(), 2);
        script.record(9, SEGFAULT);
        round(&mut collector, &host, 20).unwrap();
        assert_eq!(collector.take_events().len(), 1);
    }

    #[test]
    fn events_never_taken_stay_bounded() {
        let settings = KernelLogSettings { max_events_per_round: 4, ..Default::default() };
        let (mut collector, script, host) = setup(settings);
        for round_number in 0..5_u64 {
            for offset in 0..10 {
                script.record(round_number * 10 + offset, SEGFAULT);
            }
            round(&mut collector, &host, 10 + round_number).unwrap();
        }
        assert_eq!(collector.take_events().len(), 4);
    }

    #[test]
    fn malformed_records_are_counted_and_skipped_without_losing_the_next_one() {
        let (mut collector, script, host) = setup(KernelLogSettings::default());
        script.raw(b"garbage without a header\n").raw(&[0xff, 0xfe, b';', b'\n']).record(2, KILL);
        let samples = round(&mut collector, &host, 10).unwrap();
        assert_eq!(counter(&samples, "kernel.log_malformed_total"), 2);
        assert_eq!(counter(&samples, "kernel.log_records_total"), 1);
        assert_eq!(counter(&samples, "kernel.log_oom_kills_total"), 1);
    }

    #[test]
    fn a_denied_device_is_reported_as_denied_and_retried_later() {
        let (mut collector, script, host) = setup(KernelLogSettings::default());
        script.refuse(Some(ErrorKind::PermissionDenied));
        let error = round(&mut collector, &host, 10).unwrap_err();
        let (state, reason) = error.capability();
        assert_eq!(state, CapabilityState::Denied);
        assert_eq!(reason, ReasonCode::PermissionDenied);
        script.refuse(None);
        let samples = round(&mut collector, &host, 20).unwrap();
        assert_eq!(samples.len(), 11);
        assert_eq!(script.opens(), [Start::End]);
    }

    #[test]
    fn a_missing_device_is_reported_as_unsupported() {
        let (mut collector, script, host) = setup(KernelLogSettings::default());
        script.refuse(Some(ErrorKind::NotFound));
        let error = round(&mut collector, &host, 10).unwrap_err();
        let (state, reason) = error.capability();
        assert_eq!(state, CapabilityState::Unsupported);
        assert_eq!(reason, ReasonCode::NotPresent);
    }

    #[test]
    fn after_a_read_failure_the_device_is_reopened_and_the_old_records_are_not_counted_twice() {
        let (mut collector, script, host) = setup(KernelLogSettings::default());
        script.record(5, KILL).record(6, "x").fail(ErrorKind::Other);
        let error = round(&mut collector, &host, 10).unwrap_err();
        assert!(matches!(error, CollectError::Read { .. }));
        script.record(4, KILL).record(5, KILL).record(6, "x").record(9, SEGFAULT);
        let samples = round(&mut collector, &host, 20).unwrap();
        assert_eq!(script.opens(), [Start::End, Start::Beginning]);
        assert_eq!(counter(&samples, "kernel.log_records_total"), 3);
        assert_eq!(counter(&samples, "kernel.log_oom_kills_total"), 1);
        assert_eq!(counter(&samples, "kernel.log_segfaults_total"), 1);
        assert_eq!(counter(&samples, "kernel.log_dropped_total"), 2);
        assert_eq!(kinds(&collector.take_events()), ["oom_kill", "segfault"]);
    }

    #[test]
    fn a_buffer_the_kernel_calls_too_small_forgets_the_position_and_resumes_at_the_end() {
        let (mut collector, script, host) = setup(KernelLogSettings::default());
        script.record(5, "x").fail(ErrorKind::InvalidInput);
        assert!(round(&mut collector, &host, 10).is_err());
        script.record(100, KILL);
        let samples = round(&mut collector, &host, 20).unwrap();
        assert_eq!(script.opens(), [Start::End, Start::End]);
        assert_eq!(counter(&samples, "kernel.log_dropped_total"), 0);
        assert_eq!(counter(&samples, "kernel.log_oom_kills_total"), 1);
    }

    #[test]
    fn a_new_boot_starts_a_new_log_at_the_end_with_the_new_boot_id() {
        let (mut collector, script, host) = setup(KernelLogSettings::default());
        script.record(500, KILL);
        round(&mut collector, &host, 10).unwrap();
        assert_eq!(collector.take_events().len(), 1);
        host.proc("sys/kernel/random/boot_id", "d0e5d6aa-0000-4000-8000-000000000002\n");
        script.record(3, SEGFAULT);
        let samples = round(&mut collector, &host, 20).unwrap();
        assert_eq!(script.opens(), [Start::End, Start::End]);
        assert_eq!(counter(&samples, "kernel.log_dropped_total"), 0);
        let events = collector.take_events();
        let HostEvent::Kernel(event) = &events[0] else { unreachable!() };
        assert_eq!(event.evidence.boot_id, "d0e5d6aa-0000-4000-8000-000000000002");
        assert_eq!(event.evidence.sequence, 3);
    }

    #[test]
    fn a_missing_boot_id_is_recorded_as_unknown_and_the_log_is_still_read() {
        let script = Script::default();
        let host = FakeHost::new();
        let mut collector =
            KernelLogCollector::with_opener(KernelLogSettings::default(), Box::new(script.clone()));
        script.record(1, KILL);
        round(&mut collector, &host, 10).unwrap();
        let events = collector.take_events();
        let HostEvent::Kernel(event) = &events[0] else { unreachable!() };
        assert_eq!(event.evidence.boot_id, "unknown");
    }

    #[test]
    fn a_long_boot_id_is_cut_and_never_trusted_for_its_shape() {
        let (mut collector, script, host) = setup(KernelLogSettings::default());
        host.proc("sys/kernel/random/boot_id", &"z".repeat(500));
        script.record(1, KILL);
        round(&mut collector, &host, 10).unwrap();
        let events = collector.take_events();
        let HostEvent::Kernel(event) = &events[0] else { unreachable!() };
        assert_eq!(event.evidence.boot_id.len(), 64);
    }

    #[test]
    fn the_debug_output_names_the_state_but_not_the_records() {
        let (mut collector, script, host) = setup(KernelLogSettings::default());
        script.record(1, KILL);
        round(&mut collector, &host, 10).unwrap();
        let text = format!("{collector:?}");
        assert!(text.contains("KernelLogCollector"));
        assert!(text.contains("attached: true"));
        assert!(!text.contains("worker"));
    }

    #[test]
    fn the_collector_goes_by_its_configuration_name() {
        let (collector, _, _) = setup(KernelLogSettings::default());
        assert_eq!(collector.name(), "kernel-log");
    }

    #[test]
    fn the_settings_are_strict_toml_with_defaults() {
        let settings: KernelLogSettings = toml::from_str("").unwrap();
        assert_eq!(settings, KernelLogSettings::default());
        let settings: KernelLogSettings = toml::from_str("max_events_per_round = 5").unwrap();
        assert_eq!(settings.max_events_per_round, 5);
        assert_eq!(
            settings.max_records_per_round,
            KernelLogSettings::default().max_records_per_round
        );
        assert!(toml::from_str::<KernelLogSettings>("max_records = 5").is_err());
    }

    #[test]
    fn an_empty_name_set_of_samples_is_never_returned_for_a_working_device() {
        let (mut collector, _, host) = setup(KernelLogSettings::default());
        let samples = round(&mut collector, &host, 10).unwrap();
        assert!(has(&samples, "kernel.log_records_total"));
        assert!(has(&samples, "kernel.log_allocation_failures_total"));
    }

    fn with_position(dir: &Path) -> KernelLogSettings {
        KernelLogSettings { position_file: Some(dir.join("position")), ..Default::default() }
    }

    fn saved(dir: &Path) -> Option<u64> {
        crate::kernel_log::position::load(&dir.join("position"), BOOT)
    }

    #[test]
    fn a_restart_resumes_after_the_saved_position_and_replays_nothing_older() {
        let dir = tempfile::tempdir().unwrap();
        let (mut first, script, host) = setup(with_position(dir.path()));
        script.record(3, "x").record(4, KILL).record(5, "y");
        round(&mut first, &host, 10).unwrap();
        assert_eq!(script.opens(), [Start::End]);
        assert_eq!(saved(dir.path()), Some(5));
        let (mut second, script, host) = setup(with_position(dir.path()));
        script.record(4, KILL).record(5, "y").record(6, SEGFAULT).record(7, "z");
        let samples = round(&mut second, &host, 20).unwrap();
        assert_eq!(script.opens(), [Start::Beginning]);
        assert_eq!(counter(&samples, "kernel.log_records_total"), 2);
        assert_eq!(counter(&samples, "kernel.log_segfaults_total"), 1);
        assert_eq!(counter(&samples, "kernel.log_oom_kills_total"), 0);
        assert_eq!(counter(&samples, "kernel.log_dropped_total"), 0);
        assert_eq!(kinds(&second.take_events()), ["segfault"]);
        assert_eq!(saved(dir.path()), Some(7));
    }

    #[test]
    fn records_the_kernel_dropped_while_the_agent_was_down_are_counted() {
        let dir = tempfile::tempdir().unwrap();
        let (mut first, script, host) = setup(with_position(dir.path()));
        script.record(5, "x");
        round(&mut first, &host, 10).unwrap();
        let (mut second, script, host) = setup(with_position(dir.path()));
        script.record(9, "y");
        let samples = round(&mut second, &host, 20).unwrap();
        assert_eq!(counter(&samples, "kernel.log_dropped_total"), 3);
        assert_eq!(counter(&samples, "kernel.log_records_total"), 1);
    }

    #[test]
    fn a_position_from_another_boot_is_ignored_and_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let (mut first, script, host) = setup(with_position(dir.path()));
        script.record(90, "x");
        round(&mut first, &host, 10).unwrap();
        assert_eq!(saved(dir.path()), Some(90));
        let (mut second, script, host) = setup(with_position(dir.path()));
        let other = "d0e5d6aa-0000-4000-8000-000000000002";
        host.proc("sys/kernel/random/boot_id", &format!("{other}\n"));
        script.record(1, SEGFAULT).record(2, "y");
        let samples = round(&mut second, &host, 20).unwrap();
        assert_eq!(script.opens(), [Start::End]);
        assert_eq!(counter(&samples, "kernel.log_records_total"), 2);
        assert_eq!(counter(&samples, "kernel.log_dropped_total"), 0);
        assert_eq!(saved(dir.path()), None);
        assert_eq!(crate::kernel_log::position::load(&dir.path().join("position"), other), Some(2));
    }

    #[test]
    fn a_corrupt_position_file_is_ignored_and_then_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("position"), b"\xff\x00 not a position").unwrap();
        let (mut collector, script, host) = setup(with_position(dir.path()));
        script.record(8, "x");
        let samples = round(&mut collector, &host, 10).unwrap();
        assert_eq!(script.opens(), [Start::End]);
        assert_eq!(counter(&samples, "kernel.log_records_total"), 1);
        assert_eq!(saved(dir.path()), Some(8));
    }

    #[test]
    fn a_missing_directory_degrades_the_round_and_keeps_the_samples() {
        let dir = tempfile::tempdir().unwrap();
        let settings = KernelLogSettings {
            position_file: Some(dir.path().join("absent").join("position")),
            ..Default::default()
        };
        let (mut collector, script, host) = setup(settings);
        script.record(1, "x");
        let context = host.context(10);
        let samples = collector.collect(&context).unwrap();
        assert_eq!(counter(&samples, "kernel.log_records_total"), 1);
        let notes = context.notes().take();
        assert_eq!(notes.len(), 1);
        assert!(!dir.path().join("absent").exists());
    }

    #[test]
    fn the_position_is_written_only_when_it_moves() {
        let dir = tempfile::tempdir().unwrap();
        let (mut collector, script, host) = setup(with_position(dir.path()));
        script.record(1, "x");
        round(&mut collector, &host, 10).unwrap();
        std::fs::remove_file(dir.path().join("position")).unwrap();
        round(&mut collector, &host, 20).unwrap();
        assert_eq!(saved(dir.path()), None);
        script.record(2, "y");
        round(&mut collector, &host, 30).unwrap();
        assert_eq!(saved(dir.path()), Some(2));
    }

    #[test]
    fn nothing_is_stored_when_the_boot_cannot_be_identified() {
        let dir = tempfile::tempdir().unwrap();
        let script = Script::default();
        let host = FakeHost::new();
        let mut collector =
            KernelLogCollector::with_opener(with_position(dir.path()), Box::new(script.clone()));
        script.record(1, "x");
        round(&mut collector, &host, 10).unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn without_a_position_file_nothing_is_written_and_a_restart_starts_at_the_end() {
        let (mut collector, script, host) = setup(KernelLogSettings::default());
        script.record(1, "x");
        round(&mut collector, &host, 10).unwrap();
        let (mut again, script, host) = setup(KernelLogSettings::default());
        script.record(1, "x");
        round(&mut again, &host, 10).unwrap();
        assert_eq!(script.opens(), [Start::End]);
    }

    #[test]
    fn the_position_file_must_be_an_absolute_path_to_a_file() {
        let mut settings = KernelLogSettings::default();
        assert_eq!(settings.validate(), Ok(()));
        settings.position_file = Some("/var/lib/sysora/kernel-log.position".into());
        assert_eq!(settings.validate(), Ok(()));
        for bad in ["position", "relative/position", "/"] {
            settings.position_file = Some(bad.into());
            assert!(settings.validate().is_err(), "{bad}");
        }
    }
}
