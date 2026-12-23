use std::any::Any;
use std::collections::BTreeMap;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use crate::profile::Stopwatch;
use crate::queue::BoundedQueue;
use crate::{FlowConfig, Record, Sink, SinkFlow};

const MAX_BATCH: usize = 256;
const NO_LATENCY: u64 = u64::MAX;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SinkStatus {
    pub name: String,
    pub failing: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<serde_json::Value>,
}

#[derive(Debug)]
struct Shared {
    failing: AtomicBool,
    delivered: AtomicU64,
    errors: AtomicU64,
    abandoned: AtomicU64,
    last_latency_micros: AtomicU64,
    cpu_micros: AtomicU64,
    detail: Mutex<Option<serde_json::Value>>,
    finished: Mutex<bool>,
    finished_changed: Condvar,
}

impl Shared {
    fn new() -> Self {
        Self {
            failing: AtomicBool::new(false),
            delivered: AtomicU64::new(0),
            errors: AtomicU64::new(0),
            abandoned: AtomicU64::new(0),
            last_latency_micros: AtomicU64::new(NO_LATENCY),
            cpu_micros: AtomicU64::new(0),
            detail: Mutex::new(None),
            finished: Mutex::new(false),
            finished_changed: Condvar::new(),
        }
    }

    fn store_detail(&self, detail: Option<serde_json::Value>) {
        *self.detail.lock().unwrap_or_else(PoisonError::into_inner) = detail;
    }

    fn finish(&self) {
        *self.finished.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.finished_changed.notify_all();
    }

    fn wait_finished(&self, timeout: Duration) -> bool {
        let guard = self.finished.lock().unwrap_or_else(PoisonError::into_inner);
        let (guard, _) = self
            .finished_changed
            .wait_timeout_while(guard, timeout, |finished| !*finished)
            .unwrap_or_else(PoisonError::into_inner);
        *guard
    }
}

#[derive(Debug)]
struct Channel {
    name: String,
    label: String,
    queue: Arc<BoundedQueue<Record>>,
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Delivery {
    pub(crate) queued: usize,
    pub(crate) dropped: usize,
    pub(crate) pending: usize,
    pub(crate) waited: Duration,
}

#[derive(Clone, Copy, Debug, Default)]
struct Carried {
    enqueued: u64,
    delivered: u64,
    dropped: u64,
    errors: u64,
    abandoned: u64,
    cpu_micros: u64,
}

#[derive(Debug)]
pub(crate) struct Publisher {
    channels: Vec<Channel>,
    flow: FlowConfig,
    cpu_seen_micros: u64,
    carried: BTreeMap<String, Carried>,
}

impl Publisher {
    pub(crate) fn new(sinks: Vec<Box<dyn Sink>>, flow: &FlowConfig) -> io::Result<Self> {
        let mut publisher = Self {
            channels: start(sinks, flow)?,
            flow: flow.clone(),
            cpu_seen_micros: 0,
            carried: BTreeMap::new(),
        };
        publisher.relabel();
        Ok(publisher)
    }

    pub(crate) fn len(&self) -> usize {
        self.channels.len()
    }

    pub(crate) fn replace_front(
        &mut self,
        count: usize,
        sinks: Vec<Box<dyn Sink>>,
        flow: &FlowConfig,
    ) -> io::Result<()> {
        let count = count.min(self.channels.len());
        let mut fresh = start(sinks, flow)?;
        let mut retired: Vec<Channel> = self.channels.drain(..count).collect();
        drain(&mut retired, self.flow.flush_timeout);
        for channel in &retired {
            self.carry(channel);
        }
        fresh.append(&mut self.channels);
        self.channels = fresh;
        self.flow = flow.clone();
        self.relabel();
        Ok(())
    }

    fn carry(&mut self, channel: &Channel) {
        let stats = channel.queue.stats();
        let carried = self.carried.entry(channel.label.clone()).or_default();
        carried.enqueued += stats.enqueued;
        carried.dropped += stats.dropped;
        carried.delivered += channel.shared.delivered.load(Ordering::Relaxed);
        carried.errors += channel.shared.errors.load(Ordering::Relaxed);
        carried.abandoned += channel.shared.abandoned.load(Ordering::Relaxed);
        carried.cpu_micros += channel.shared.cpu_micros.load(Ordering::Relaxed);
    }

    fn relabel(&mut self) {
        let mut seen: Vec<String> = Vec::with_capacity(self.channels.len());
        for channel in &mut self.channels {
            channel.label = unique_label(&channel.name, seen.iter().map(String::as_str));
            seen.push(channel.name.clone());
        }
    }

    pub(crate) fn errors(&self) -> u64 {
        let live: u64 =
            self.channels.iter().map(|channel| channel.shared.errors.load(Ordering::Relaxed)).sum();
        live + self.carried.values().map(|carried| carried.errors).sum::<u64>()
    }

    pub(crate) fn dropped(&self) -> u64 {
        let live: u64 = self.channels.iter().map(|channel| channel.queue.stats().dropped).sum();
        live + self.carried.values().map(|carried| carried.dropped).sum::<u64>()
    }

    pub(crate) fn statuses(&self) -> Vec<SinkStatus> {
        self.channels
            .iter()
            .map(|channel| SinkStatus {
                name: channel.name.clone(),
                failing: channel.shared.failing.load(Ordering::Relaxed),
                detail: channel
                    .shared
                    .detail
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone(),
            })
            .collect()
    }

    pub(crate) fn flows(&self) -> Vec<SinkFlow> {
        self.channels
            .iter()
            .map(|channel| {
                let stats = channel.queue.stats();
                let latency = channel.shared.last_latency_micros.load(Ordering::Relaxed);
                let before = self.carried.get(&channel.label).copied().unwrap_or_default();
                SinkFlow {
                    name: channel.label.clone(),
                    depth: stats.depth + stats.in_flight,
                    capacity: stats.capacity,
                    high_water: stats.high_water,
                    enqueued: before.enqueued + stats.enqueued,
                    delivered: before.delivered + channel.shared.delivered.load(Ordering::Relaxed),
                    dropped: before.dropped + stats.dropped,
                    errors: before.errors + channel.shared.errors.load(Ordering::Relaxed),
                    abandoned: before.abandoned + channel.shared.abandoned.load(Ordering::Relaxed),
                    last_latency_micros: (latency != NO_LATENCY).then_some(latency),
                }
            })
            .collect()
    }

    pub(crate) fn fullest(&self) -> f64 {
        self.channels
            .iter()
            .map(|channel| {
                let stats = channel.queue.stats();
                lossy(stats.depth) / lossy(stats.capacity.max(1))
            })
            .fold(0.0, f64::max)
    }

    pub(crate) fn take_worker_cpu(&mut self) -> Duration {
        let live: u64 = self
            .channels
            .iter()
            .map(|channel| channel.shared.cpu_micros.load(Ordering::Relaxed))
            .sum();
        let total = live + self.carried.values().map(|carried| carried.cpu_micros).sum::<u64>();
        let delta = total.saturating_sub(self.cpu_seen_micros);
        self.cpu_seen_micros = total;
        Duration::from_micros(delta)
    }

    pub(crate) fn publish(&self, records: &[Record]) -> Delivery {
        let mut delivery = Delivery::default();
        if records.is_empty() {
            return delivery;
        }
        let mut waiting = Vec::new();
        for (index, channel) in self.channels.iter().enumerate() {
            let was_idle = channel.queue.is_idle();
            let pushed = channel.queue.push_all(records.iter().cloned());
            delivery.queued += pushed.accepted;
            delivery.dropped += pushed.dropped;
            if was_idle {
                waiting.push(index);
            }
        }
        let started = Instant::now();
        for index in waiting {
            let remaining = self.flow.settle.saturating_sub(started.elapsed());
            if !self.channels[index].queue.wait_idle(remaining) {
                delivery.pending += 1;
            }
        }
        delivery.waited = started.elapsed();
        delivery
    }

    pub(crate) fn flush(&mut self) {
        drain(&mut self.channels, self.flow.flush_timeout);
    }
}

fn start(sinks: Vec<Box<dyn Sink>>, flow: &FlowConfig) -> io::Result<Vec<Channel>> {
    let mut channels = Vec::with_capacity(sinks.len());
    for (index, sink) in sinks.into_iter().enumerate() {
        let name = sink.name().to_owned();
        let queue = Arc::new(BoundedQueue::new(flow.sink_queue_records, flow.drop));
        let shared = Arc::new(Shared::new());
        let worker = {
            let queue = Arc::clone(&queue);
            let shared = Arc::clone(&shared);
            thread::Builder::new()
                .name(format!("sysora-sink-{index}"))
                .spawn(move || work(sink, &queue, &shared))?
        };
        channels.push(Channel { label: name.clone(), name, queue, shared, worker: Some(worker) });
    }
    Ok(channels)
}

fn drain(channels: &mut [Channel], timeout: Duration) {
    let deadline = Instant::now() + timeout;
    for channel in channels.iter() {
        channel.queue.wait_idle(deadline.saturating_duration_since(Instant::now()));
        channel.queue.close();
    }
    for channel in channels.iter_mut() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let Some(worker) = channel.worker.take() else {
            continue;
        };
        if channel.shared.wait_finished(remaining) {
            let _ = worker.join();
            continue;
        }
        let stats = channel.queue.stats();
        let lost = u64::try_from(stats.depth + stats.in_flight).unwrap_or(u64::MAX);
        channel.shared.abandoned.fetch_add(lost, Ordering::Relaxed);
        warn!(sink = %channel.name, records = lost, "the sink did not finish before the flush timeout, its records were abandoned");
    }
}

impl Drop for Publisher {
    fn drop(&mut self) {
        for channel in &self.channels {
            channel.queue.close();
        }
    }
}

fn lossy(value: usize) -> f64 {
    sysora_telemetry::count_as_f64(value)
}

fn unique_label<'a>(name: &str, existing: impl Iterator<Item = &'a str>) -> String {
    let same = existing.filter(|other| *other == name).count();
    if same == 0 { name.to_owned() } else { format!("{name}#{}", same + 1) }
}

fn work(mut sink: Box<dyn Sink>, queue: &BoundedQueue<Record>, shared: &Shared) {
    let name = sink.name().to_owned();
    shared.store_detail(sink.detail());
    while let Some(batch) = queue.take(MAX_BATCH) {
        let watch = Stopwatch::start();
        let outcome = catch_unwind(AssertUnwindSafe(|| sink.publish(&batch)));
        let lap = watch.lap();
        shared.last_latency_micros.store(micros(lap.wall), Ordering::Relaxed);
        if let Some(cpu) = lap.cpu {
            shared.cpu_micros.fetch_add(micros(cpu), Ordering::Relaxed);
        }
        match outcome {
            Ok(Ok(())) => {
                shared.delivered.fetch_add(count(batch.len()), Ordering::Relaxed);
                if shared.failing.swap(false, Ordering::Relaxed) {
                    info!(sink = %name, "the sink recovered");
                }
            }
            Ok(Err(error)) => failed(&name, shared, &error.to_string()),
            Err(payload) => failed(&name, shared, &panic_message(payload.as_ref())),
        }
        shared.store_detail(sink.detail());
        queue.finish(batch.len());
    }
    match catch_unwind(AssertUnwindSafe(|| sink.flush())) {
        Ok(Ok(())) => {}
        Ok(Err(error)) => warn!(sink = %name, %error, "the sink could not flush"),
        Err(payload) => {
            warn!(sink = %name, message = %panic_message(payload.as_ref()), "the sink panicked while flushing");
        }
    }
    shared.finish();
}

fn failed(name: &str, shared: &Shared, message: &str) {
    shared.errors.fetch_add(1, Ordering::Relaxed);
    if !shared.failing.swap(true, Ordering::Relaxed) {
        warn!(sink = name, error = message, "the sink is failing, records are being dropped");
    }
}

fn panic_message(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|message| (*message).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "the sink panicked".to_owned())
}

fn micros(duration: Duration) -> u64 {
    u64::try_from(duration.as_micros()).unwrap_or(u64::MAX)
}

fn count(value: usize) -> u64 {
    u64::try_from(value).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use sysora_observers::{Domain, Finding, Phase, Severity, Subject};
    use sysora_telemetry::Timestamp;

    use super::Publisher;
    use crate::{DropPolicy, FlowConfig, MemorySink, Record, Sink, SinkError};

    const PATIENCE: Duration = Duration::from_secs(10);

    struct Switchable {
        broken: Arc<AtomicBool>,
    }

    impl Sink for Switchable {
        fn name(&self) -> &'static str {
            "switchable"
        }

        fn publish(&mut self, _records: &[Record]) -> Result<(), SinkError> {
            if self.broken.load(Ordering::SeqCst) {
                Err(SinkError::Write {
                    target: "switchable".to_owned(),
                    source: io::Error::other("disk full"),
                })
            } else {
                Ok(())
            }
        }
    }

    struct Gated {
        started: Sender<()>,
        release: Receiver<()>,
        delivered: Arc<Mutex<Vec<u64>>>,
    }

    impl Sink for Gated {
        fn name(&self) -> &'static str {
            "gated"
        }

        fn publish(&mut self, records: &[Record]) -> Result<(), SinkError> {
            self.started.send(()).ok();
            self.release.recv_timeout(PATIENCE).ok();
            let mut delivered = self.delivered.lock().unwrap();
            delivered.extend(records.iter().map(|record| record.header().seq));
            Ok(())
        }
    }

    struct Panicking {
        remaining: u32,
        delivered: Arc<Mutex<u32>>,
    }

    impl Sink for Panicking {
        fn name(&self) -> &'static str {
            "panicking"
        }

        fn publish(&mut self, _records: &[Record]) -> Result<(), SinkError> {
            if self.remaining > 0 {
                self.remaining -= 1;
                panic!("the sink exploded");
            }
            *self.delivered.lock().unwrap() += 1;
            Ok(())
        }
    }

    fn record(seq: u64) -> Record {
        Record::Finding {
            header: crate::sink::Header::new("boot", seq),
            resource: BTreeMap::new(),
            finding: Finding {
                at: Timestamp::from_unix_millis(1),
                observer: "threshold".to_owned(),
                rule: "memory.high_usage".to_owned(),
                domain: Domain::Memory,
                severity: Severity::Warning,
                phase: Phase::Raised,
                subject: Subject { metric: "mem.used_percent".to_owned(), labels: BTreeMap::new() },
                summary: "Memory usage is high".to_owned(),
                evidence: BTreeMap::new(),
                windows: Vec::new(),
            },
        }
    }

    fn flow(capacity: usize, policy: DropPolicy, settle: Duration) -> FlowConfig {
        FlowConfig {
            sink_queue_records: capacity,
            drop: policy,
            settle,
            flush_timeout: Duration::from_millis(300),
        }
    }

    fn patient() -> FlowConfig {
        FlowConfig { settle: Duration::from_secs(5), ..FlowConfig::default() }
    }

    fn gated(delivered: &Arc<Mutex<Vec<u64>>>) -> (Gated, Receiver<()>, Sender<()>) {
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let sink =
            Gated { started: started_tx, release: release_rx, delivered: Arc::clone(delivered) };
        (sink, started_rx, release_tx)
    }

    struct Detailed;

    impl Sink for Detailed {
        fn name(&self) -> &'static str {
            "detailed"
        }

        fn publish(&mut self, _records: &[Record]) -> Result<(), SinkError> {
            Ok(())
        }

        fn detail(&self) -> Option<serde_json::Value> {
            Some(serde_json::json!({"state": "connected"}))
        }
    }

    #[test]
    fn a_sink_can_report_detail_and_others_report_none() {
        let sinks: Vec<Box<dyn Sink>> = vec![Box::new(Detailed), Box::new(MemorySink::new())];
        let publisher = Publisher::new(sinks, &FlowConfig::default()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut statuses = publisher.statuses();
        while statuses[0].detail.is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
            statuses = publisher.statuses();
        }
        assert_eq!(statuses[0].detail, Some(serde_json::json!({"state": "connected"})));
        assert_eq!(statuses[1].detail, None);
        let text = serde_json::to_string(&statuses[1]).unwrap();
        assert!(!text.contains("detail"));
    }

    #[test]
    fn records_reach_every_sink_in_order() {
        let first = MemorySink::new();
        let second = MemorySink::new();
        let publisher =
            Publisher::new(vec![Box::new(first.clone()), Box::new(second.clone())], &patient())
                .unwrap();
        publisher.publish(&[record(1), record(2)]);
        publisher.publish(&[record(3)]);
        for sink in [&first, &second] {
            let seqs: Vec<u64> = sink.records().iter().map(|record| record.header().seq).collect();
            assert_eq!(seqs, [1, 2, 3]);
        }
        assert_eq!(publisher.len(), 2);
    }

    #[test]
    fn an_empty_batch_touches_no_sink() {
        let broken = Arc::new(AtomicBool::new(true));
        let publisher = Publisher::new(vec![Box::new(Switchable { broken })], &patient()).unwrap();
        let delivery = publisher.publish(&[]);
        assert_eq!((delivery.queued, delivery.dropped), (0, 0));
        assert_eq!(publisher.errors(), 0);
    }

    #[test]
    fn a_failing_sink_does_not_stop_the_others() {
        let broken = Arc::new(AtomicBool::new(true));
        let healthy = MemorySink::new();
        let publisher = Publisher::new(
            vec![Box::new(Switchable { broken: Arc::clone(&broken) }), Box::new(healthy.clone())],
            &patient(),
        )
        .unwrap();
        publisher.publish(&[record(1)]);
        assert_eq!(healthy.records().len(), 1);
        assert_eq!(publisher.errors(), 1);
        let statuses = publisher.statuses();
        assert!(statuses[0].failing);
        assert!(!statuses[1].failing);
    }

    #[test]
    fn errors_accumulate_and_a_sink_can_recover() {
        let broken = Arc::new(AtomicBool::new(true));
        let publisher =
            Publisher::new(vec![Box::new(Switchable { broken: Arc::clone(&broken) })], &patient())
                .unwrap();
        publisher.publish(&[record(1)]);
        publisher.publish(&[record(2)]);
        assert_eq!(publisher.errors(), 2);
        broken.store(false, Ordering::SeqCst);
        publisher.publish(&[record(3)]);
        assert!(!publisher.statuses()[0].failing);
        assert_eq!(publisher.errors(), 2);
    }

    #[test]
    fn a_blocked_sink_never_blocks_the_round_and_its_queue_stays_bounded() {
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let (sink, started, release) = gated(&delivered);
        let publisher =
            Publisher::new(vec![Box::new(sink)], &flow(8, DropPolicy::Oldest, Duration::ZERO))
                .unwrap();
        publisher.publish(&[record(0)]);
        started.recv_timeout(PATIENCE).unwrap();
        let begun = Instant::now();
        let mut dropped = 0;
        for seq in 1..=100 {
            let delivery = publisher.publish(&[record(seq)]);
            dropped += delivery.dropped;
        }
        assert!(begun.elapsed() < Duration::from_secs(5), "{:?}", begun.elapsed());
        let flows = publisher.flows();
        assert_eq!(flows[0].high_water, 8);
        assert_eq!(flows[0].depth, 9);
        assert_eq!(flows[0].dropped, 92);
        assert_eq!(dropped, 92);
        assert_eq!(flows[0].capacity, 8);
        release.send(()).unwrap();
        for _ in 0..9 {
            release.send(()).ok();
        }
    }

    #[test]
    fn the_oldest_policy_delivers_the_newest_records_after_a_stall() {
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let (sink, started, release) = gated(&delivered);
        let mut publisher =
            Publisher::new(vec![Box::new(sink)], &flow(4, DropPolicy::Oldest, Duration::ZERO))
                .unwrap();
        publisher.publish(&[record(0)]);
        started.recv_timeout(PATIENCE).unwrap();
        for seq in 1..=10 {
            publisher.publish(&[record(seq)]);
        }
        for _ in 0..6 {
            release.send(()).unwrap();
        }
        publisher.flush();
        assert_eq!(*delivered.lock().unwrap(), [0, 7, 8, 9, 10]);
    }

    #[test]
    fn the_newest_policy_delivers_the_oldest_records_after_a_stall() {
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let (sink, started, release) = gated(&delivered);
        let mut publisher =
            Publisher::new(vec![Box::new(sink)], &flow(4, DropPolicy::Newest, Duration::ZERO))
                .unwrap();
        publisher.publish(&[record(0)]);
        started.recv_timeout(PATIENCE).unwrap();
        for seq in 1..=10 {
            publisher.publish(&[record(seq)]);
        }
        for _ in 0..6 {
            release.send(()).unwrap();
        }
        publisher.flush();
        assert_eq!(*delivered.lock().unwrap(), [0, 1, 2, 3, 4]);
    }

    #[test]
    fn the_round_waits_once_for_a_slow_sink_and_never_again_while_it_stays_slow() {
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let (sink, started, release) = gated(&delivered);
        let publisher = Publisher::new(
            vec![Box::new(sink)],
            &flow(8, DropPolicy::Oldest, Duration::from_millis(120)),
        )
        .unwrap();
        let first = publisher.publish(&[record(0)]);
        started.recv_timeout(PATIENCE).unwrap();
        assert!(first.waited >= Duration::from_millis(100), "{:?}", first.waited);
        assert_eq!(first.pending, 1);
        let second = publisher.publish(&[record(1)]);
        assert_eq!(second.pending, 0);
        assert!(second.waited < Duration::from_millis(100), "{:?}", second.waited);
        for _ in 0..4 {
            release.send(()).ok();
        }
    }

    #[test]
    fn a_healthy_sink_is_waited_for_only_as_long_as_it_takes() {
        let sink = MemorySink::new();
        let publisher = Publisher::new(
            vec![Box::new(sink)],
            &flow(8, DropPolicy::Oldest, Duration::from_secs(5)),
        )
        .unwrap();
        let delivery = publisher.publish(&[record(1)]);
        assert_eq!(delivery.pending, 0);
        assert!(delivery.waited < Duration::from_secs(2), "{:?}", delivery.waited);
    }

    #[test]
    fn a_sink_that_panics_keeps_its_worker_and_counts_the_failure() {
        let delivered = Arc::new(Mutex::new(0));
        let publisher = Publisher::new(
            vec![Box::new(Panicking { remaining: 1, delivered: Arc::clone(&delivered) })],
            &patient(),
        )
        .unwrap();
        publisher.publish(&[record(1)]);
        assert_eq!(publisher.errors(), 1);
        assert!(publisher.statuses()[0].failing);
        publisher.publish(&[record(2)]);
        assert_eq!(*delivered.lock().unwrap(), 1);
        assert!(!publisher.statuses()[0].failing);
    }

    #[test]
    fn flushing_drains_a_healthy_sink_before_returning() {
        let sink = MemorySink::new();
        let mut publisher = Publisher::new(
            vec![Box::new(sink.clone())],
            &flow(64, DropPolicy::Oldest, Duration::ZERO),
        )
        .unwrap();
        for seq in 0..50 {
            publisher.publish(&[record(seq)]);
        }
        publisher.flush();
        assert_eq!(sink.records().len(), 50);
        assert_eq!(publisher.flows()[0].abandoned, 0);
    }

    #[test]
    fn flushing_gives_up_on_a_stuck_sink_within_the_timeout_and_counts_what_it_abandoned() {
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let (sink, started, release) = gated(&delivered);
        let mut publisher =
            Publisher::new(vec![Box::new(sink)], &flow(8, DropPolicy::Oldest, Duration::ZERO))
                .unwrap();
        publisher.publish(&[record(0)]);
        started.recv_timeout(PATIENCE).unwrap();
        publisher.publish(&[record(1), record(2)]);
        let begun = Instant::now();
        publisher.flush();
        assert!(begun.elapsed() < Duration::from_secs(5), "{:?}", begun.elapsed());
        assert_eq!(publisher.flows()[0].abandoned, 3);
        for _ in 0..4 {
            release.send(()).ok();
        }
    }

    #[test]
    fn publishing_after_the_flush_counts_the_records_as_dropped() {
        let sink = MemorySink::new();
        let mut publisher = Publisher::new(vec![Box::new(sink.clone())], &patient()).unwrap();
        publisher.flush();
        let delivery = publisher.publish(&[record(1), record(2)]);
        assert_eq!((delivery.queued, delivery.dropped), (0, 2));
        assert_eq!(sink.records(), Vec::new());
    }

    #[test]
    fn two_sinks_with_the_same_name_get_distinct_labels() {
        let publisher = Publisher::new(
            vec![
                Box::new(MemorySink::new()),
                Box::new(MemorySink::new()),
                Box::new(MemorySink::new()),
            ],
            &patient(),
        )
        .unwrap();
        let names: Vec<String> = publisher.flows().into_iter().map(|flow| flow.name).collect();
        assert_eq!(names, ["memory", "memory#2", "memory#3"]);
    }

    #[test]
    fn replacing_the_front_sinks_keeps_the_later_ones_and_never_lowers_a_counter() {
        let first = MemorySink::new();
        let kept = MemorySink::new();
        let broken = Arc::new(AtomicBool::new(true));
        let mut publisher = Publisher::new(
            vec![Box::new(Switchable { broken: Arc::clone(&broken) }), Box::new(kept.clone())],
            &patient(),
        )
        .unwrap();
        publisher.publish(&[record(1), record(2)]);
        let errors_before = publisher.errors();
        assert_eq!(errors_before, 1);
        publisher.replace_front(1, vec![Box::new(first.clone())], &patient()).unwrap();
        assert_eq!(publisher.errors(), errors_before);
        publisher.publish(&[record(3)]);
        assert_eq!(first.records().len(), 1);
        assert_eq!(kept.records().len(), 3);
        let names: Vec<String> = publisher.flows().into_iter().map(|flow| flow.name).collect();
        assert_eq!(names, ["memory", "memory#2"]);
        assert_eq!(publisher.len(), 2);
    }

    #[test]
    fn the_counters_of_a_sink_that_keeps_its_label_continue_across_a_replacement() {
        let mut publisher = Publisher::new(vec![Box::new(MemorySink::new())], &patient()).unwrap();
        publisher.publish(&[record(1), record(2), record(3)]);
        publisher.replace_front(1, vec![Box::new(MemorySink::new())], &patient()).unwrap();
        publisher.publish(&[record(4)]);
        let flow = &publisher.flows()[0];
        assert_eq!((flow.enqueued, flow.delivered), (4, 4));
    }

    #[test]
    fn a_replacement_drains_the_old_queue_before_it_returns() {
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let (sink, started, release) = gated(&delivered);
        let mut publisher = Publisher::new(
            vec![Box::new(sink)],
            &FlowConfig {
                flush_timeout: Duration::from_secs(5),
                ..flow(8, DropPolicy::Oldest, Duration::ZERO)
            },
        )
        .unwrap();
        publisher.publish(&[record(0)]);
        started.recv_timeout(PATIENCE).unwrap();
        publisher.publish(&[record(1), record(2)]);
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            for _ in 0..4 {
                release.send(()).ok();
            }
        });
        publisher.replace_front(1, vec![Box::new(MemorySink::new())], &patient()).unwrap();
        releaser.join().unwrap();
        assert_eq!(*delivered.lock().unwrap(), [0, 1, 2]);
    }

    #[test]
    fn replacing_with_no_sinks_removes_the_front_and_still_updates_the_waits() {
        let mut publisher = Publisher::new(vec![Box::new(MemorySink::new())], &patient()).unwrap();
        let quick = FlowConfig { settle: Duration::ZERO, ..patient() };
        publisher.replace_front(1, Vec::new(), &quick).unwrap();
        assert_eq!(publisher.len(), 0);
        assert_eq!(publisher.flows(), Vec::new());
        let delivery = publisher.publish(&[record(1)]);
        assert_eq!((delivery.queued, delivery.dropped), (0, 0));
    }

    #[test]
    fn the_flow_report_counts_what_was_enqueued_and_delivered() {
        let sink = MemorySink::new();
        let publisher = Publisher::new(vec![Box::new(sink)], &patient()).unwrap();
        publisher.publish(&[record(1), record(2), record(3)]);
        let flow = &publisher.flows()[0];
        assert_eq!((flow.enqueued, flow.delivered, flow.dropped, flow.depth), (3, 3, 0, 0));
        assert!(flow.last_latency_micros.is_some());
    }

    #[test]
    fn a_sink_that_never_delivered_has_no_latency_instead_of_a_zero() {
        let publisher = Publisher::new(vec![Box::new(MemorySink::new())], &patient()).unwrap();
        assert_eq!(publisher.flows()[0].last_latency_micros, None);
    }

    #[test]
    fn the_fullest_queue_is_reported_as_a_fraction_of_its_capacity() {
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let (sink, started, release) = gated(&delivered);
        let publisher =
            Publisher::new(vec![Box::new(sink)], &flow(10, DropPolicy::Oldest, Duration::ZERO))
                .unwrap();
        assert!(publisher.fullest().abs() < 1e-12);
        publisher.publish(&[record(0)]);
        started.recv_timeout(PATIENCE).unwrap();
        publisher.publish(&[record(1), record(2), record(3), record(4), record(5)]);
        assert!((publisher.fullest() - 0.5).abs() < 1e-12);
        for _ in 0..3 {
            release.send(()).ok();
        }
    }

    #[test]
    fn the_worker_cpu_is_taken_as_a_delta_since_the_previous_call() {
        let sink = MemorySink::new();
        let mut publisher = Publisher::new(vec![Box::new(sink)], &patient()).unwrap();
        for seq in 0..200 {
            publisher.publish(&[record(seq)]);
        }
        let first = publisher.take_worker_cpu();
        let second = publisher.take_worker_cpu();
        assert!(first > Duration::ZERO);
        assert_eq!(second, Duration::ZERO);
    }
}
