#![allow(clippy::unwrap_used, clippy::print_stdout)]

mod support;

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use rustix::event::PollFlags;
use rustix::fs::{CWD, FileType, Mode, OFlags, mknodat};
use sysora_collectors::CollectorsSettings;
use sysora_collectors::watch::{EventHub, EventSource, PollSource};
use sysora_host::HostPaths;
use sysora_telemetry::Timestamp;

const EVENTS: usize = 20;
const SOURCES: usize = 6;
const POLL_SECONDS: f64 = 1.0;
const SLOW_POLL_SECONDS: f64 = 10.0;
const IDLE_WINDOW: Duration = Duration::from_secs(2);

struct Pipe {
    reader: File,
    writer: File,
}

impl Pipe {
    fn new(dir: &Path) -> (Self, PollSource) {
        let path = dir.join("wake");
        mknodat(CWD, &path, FileType::Fifo, Mode::RUSR | Mode::WUSR, 0).unwrap();
        let source = PollSource::new("fifo", "fake", path.clone(), PollFlags::IN);
        let reader = open(&path, false);
        let writer = open(&path, true);
        (Self { reader, writer }, source)
    }

    fn wake(&mut self) {
        self.writer.write_all(b"x").unwrap();
    }

    fn drain(&mut self) {
        let mut sink = [0_u8; 4096];
        while self.reader.read(&mut sink).is_ok_and(|length| length > 0) {}
    }
}

fn open(path: &Path, write: bool) -> File {
    OpenOptions::new()
        .read(!write)
        .write(write)
        .custom_flags(i32::try_from(OFlags::NONBLOCK.bits()).unwrap())
        .open(path)
        .unwrap()
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

fn on_cpu_seconds() -> Option<f64> {
    let mut total = 0_u64;
    for task in fs::read_dir("/proc/self/task").ok()? {
        let text = fs::read_to_string(task.ok()?.path().join("schedstat")).ok()?;
        total += text.split_whitespace().next()?.parse::<u64>().ok()?;
    }
    Some(u32::try_from(total / 1_000).map_or(f64::MAX, f64::from) / 1e6)
}

fn round_cost_seconds(root: &Path) -> f64 {
    let paths = HostPaths::under(root);
    let mut collectors = CollectorsSettings::default().build();
    let mut costs = Vec::new();
    for round in 0..30_u64 {
        support::populate(root, round);
        let started = Instant::now();
        collectors.collect_with_elapsed(
            &paths,
            Timestamp::from_unix_millis(round * 10_000),
            Duration::from_secs(round * 10),
        );
        costs.push(started.elapsed().as_secs_f64());
    }
    median(costs[1..].to_vec())
}

fn polling_latencies(onsets: &[f64], period: f64, cost: f64) -> Vec<f64> {
    let mut latencies = Vec::new();
    for shift in 0..100 {
        let phase = period * f64::from(shift) / 100.0;
        for onset in onsets {
            let next = ((onset + phase) / period).ceil() * period - phase;
            latencies.push(next - onset + cost);
        }
    }
    latencies
}

#[test]
fn watchers_detect_sooner_than_polling_and_cost_less_than_a_slow_poll_on_a_fake_host() {
    let dir = tempfile::tempdir().unwrap();
    let (mut pipe, source) = Pipe::new(dir.path());
    let hub = EventHub::start_paced(vec![Box::new(source)], 64, Duration::from_millis(10));
    assert_eq!(hub.running(), 1);
    let started = Instant::now();
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut latencies = Vec::new();
    let mut onsets = Vec::new();
    for count in 1..=EVENTS {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        thread::sleep(Duration::from_millis(30 + seed % 50));
        pipe.drain();
        let _ = hub.drain();
        let onset = Instant::now();
        pipe.wake();
        let detected = loop {
            if let Some(found) = hub.drain().first() {
                break found.at;
            }
            assert!(onset.elapsed() < Duration::from_secs(3), "event {count} was not detected");
            thread::sleep(Duration::from_millis(1));
        };
        latencies.push(detected.saturating_duration_since(onset).as_secs_f64());
        onsets.push(onset.duration_since(started).as_secs_f64());
    }
    pipe.drain();
    let cost = round_cost_seconds(dir.path());
    let watcher_median = median(latencies.clone());
    let polling_median = median(polling_latencies(&onsets, POLL_SECONDS, cost));
    println!(
        "E4 fixture: {EVENTS} events, watcher median {watcher_median:.4} s, worst {:.4} s, polling at {POLL_SECONDS} s median {polling_median:.4} s (model on the same onsets), one round {cost:.6} s",
        latencies.iter().copied().fold(0.0, f64::max),
    );
    assert!(watcher_median <= polling_median + 0.1);
    drop(hub);

    let mut idle_pipes = Vec::new();
    let mut idle_sources: Vec<Box<dyn EventSource>> = Vec::new();
    for index in 0..SOURCES {
        let folder = dir.path().join(format!("idle{index}"));
        fs::create_dir_all(&folder).unwrap();
        let (pipe, source) = Pipe::new(&folder);
        idle_pipes.push(pipe);
        idle_sources.push(Box::new(source));
    }
    let idle = EventHub::start(idle_sources, 64);
    assert_eq!(idle.running(), SOURCES);
    let before = on_cpu_seconds();
    thread::sleep(IDLE_WINDOW);
    let after = on_cpu_seconds();
    drop(idle);
    if let (Some(before), Some(after)) = (before, after) {
        let watcher_core = (after - before) / IDLE_WINDOW.as_secs_f64();
        let polling_core = cost / SLOW_POLL_SECONDS;
        println!(
            "E4 fixture: {SOURCES} idle watchers {:.5}% of a core, polling at {SLOW_POLL_SECONDS} s {:.5}% of a core",
            watcher_core * 100.0,
            polling_core * 100.0
        );
        assert!(watcher_core <= polling_core + 0.0005);
    } else {
        println!("E4 fixture: /proc/self/task/*/schedstat is not readable, CPU not measured");
    }
}

#[test]
fn a_burst_of_wake_ups_is_rate_limited_and_loses_no_state_because_a_trigger_carries_none() {
    let dir = tempfile::tempdir().unwrap();
    let (mut pipe, source) = Pipe::new(dir.path());
    let hub = EventHub::start_paced(vec![Box::new(source)], 2, Duration::from_millis(100));
    for _ in 0..200 {
        pipe.wake();
    }
    thread::sleep(Duration::from_millis(350));
    pipe.drain();
    let delivered = hub.drain().len();
    let total = u64::try_from(delivered).unwrap() + hub.dropped();
    assert!(delivered >= 1);
    assert!(total <= 5, "{total} triggers for one burst");
}
