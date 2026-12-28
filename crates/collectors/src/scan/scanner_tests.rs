use std::collections::BTreeMap;
use std::fs::File;
use std::time::Duration;

use rustix::param::clock_ticks_per_second;
use sysora_fixtures::{FakeHost, FdTarget, ProcessSpec, Rng};
use sysora_graph::{Completeness, Listing, ProcessScan, Scan};
use sysora_telemetry::{CapabilityState, Sample, Timestamp, count_as_f64, lossy_f64};

use super::scanner::Scanner;
use super::settings::ProcessSettings;
use crate::{CollectContext, Note};

fn settings(change: impl FnOnce(&mut ProcessSettings)) -> ProcessSettings {
    let mut settings = ProcessSettings {
        scan: true,
        every: 1,
        sockets: false,
        mounts: false,
        descriptors: 0,
        time_budget: Duration::from_secs(5),
        ..ProcessSettings::default()
    };
    change(&mut settings);
    settings
}

struct Round {
    samples: Vec<Sample>,
    scans: Vec<Scan>,
    notes: Vec<Note>,
}

fn run(scanner: &mut Scanner, host: &FakeHost, seconds: u64) -> Round {
    let paths = host.paths();
    let context = CollectContext::new(&paths, Timestamp::from_unix_millis(seconds * 1_000))
        .elapsed(Duration::from_secs(seconds));
    let samples = scanner.run(&context);
    Round { samples, scans: context.take_scans(), notes: context.notes().take() }
}

fn series(samples: &[Sample], name: &str) -> Vec<(u32, f64)> {
    samples
        .iter()
        .filter(|sample| sample.metric.name() == name)
        .map(|sample| (sample.labels.get("pid").unwrap().parse().unwrap(), sample.value))
        .collect()
}

fn gauge(samples: &[Sample], name: &str) -> Option<f64> {
    samples.iter().find(|sample| sample.metric.name() == name).map(|sample| sample.value)
}

fn signal_state(notes: &[Note], name: &str) -> Option<CapabilityState> {
    notes.iter().find_map(|note| match note {
        Note::Signal { key, state, .. } if key.name() == name => Some(*state),
        _ => None,
    })
}

fn degraded(notes: &[Note]) -> Option<String> {
    notes.iter().find_map(|note| match note {
        Note::Degrade(reason) => Some(reason.detail.clone()),
        _ => None,
    })
}

fn process_scan(round: &Round) -> &ProcessScan {
    round
        .scans
        .iter()
        .find_map(|scan| match scan {
            Scan::Processes(scan) => Some(scan),
            _ => None,
        })
        .unwrap()
}

fn spawn(host: &mut FakeHost, pid: u32, comm: &str, user_ticks: u64, rss_pages: u64) {
    let mut spec = ProcessSpec::new(pid, 1, comm);
    spec.user_ticks = user_ticks;
    spec.rss_pages = rss_pages;
    spec.write(host).unwrap();
}

fn light(host: &mut FakeHost, pid: u32) {
    let spec = ProcessSpec::new(pid, 1, "p");
    host.write(format!("proc/{pid}/stat"), spec.stat_line()).unwrap();
    host.write(format!("proc/{pid}/cgroup"), "0::/\n").unwrap();
}

#[test]
fn the_busiest_processes_are_ranked_by_cpu_over_the_interval() {
    let mut host = FakeHost::new().unwrap();
    let ticks = clock_ticks_per_second();
    for pid in 100..120 {
        spawn(&mut host, pid, "worker", 0, 10);
    }
    let mut scanner = Scanner::new(settings(|s| s.top_k = 3));
    let first = run(&mut scanner, &host, 0);
    assert_eq!(series(&first.samples, "process.cpu_cores").len(), 0);
    for pid in 100..120 {
        let tenths = u64::from(pid - 99);
        spawn(&mut host, pid, "worker", tenths * ticks, 10);
    }
    let second = run(&mut scanner, &host, 10);
    let cpu = series(&second.samples, "process.cpu_cores");
    let pids: Vec<u32> = cpu.iter().map(|(pid, _)| *pid).collect();
    assert_eq!(pids, [119, 118, 117]);
    for (pid, value) in cpu {
        let expected = f64::from(pid - 99) / 10.0;
        assert!((value - expected).abs() < 1e-9, "{pid}: {value} vs {expected}");
    }
    let sample = second.samples.iter().find(|s| s.metric.name() == "process.cpu_cores").unwrap();
    assert_eq!(sample.labels.get("start"), Some("1119"));
    assert_eq!(sample.labels.get("name"), Some("worker"));
}

#[test]
fn memory_is_ranked_by_rss_and_pss_is_read_only_for_the_largest() {
    let mut host = FakeHost::new().unwrap();
    for (index, pid) in (200..205).enumerate() {
        let mut spec = ProcessSpec::new(pid, 1, "svc");
        spec.rss_pages = 1_000 * (u64::try_from(index).unwrap() + 1);
        spec.pss_kib = Some(spec.rss_pages * 3);
        spec.write(&mut host).unwrap();
    }
    let mut scanner = Scanner::new(settings(|s| {
        s.top_k = 3;
        s.pss = 2;
    }));
    let round = run(&mut scanner, &host, 0);
    let rss: Vec<u32> =
        series(&round.samples, "process.memory_rss_bytes").iter().map(|x| x.0).collect();
    assert_eq!(rss, [204, 203, 202]);
    let pss = series(&round.samples, "process.memory_pss_bytes");
    assert_eq!(pss.iter().map(|x| x.0).collect::<Vec<_>>(), [204, 203]);
    assert!((pss[0].1 - 15_000.0 * 1024.0).abs() < 1e-6);
    assert_eq!(signal_state(&round.notes, "process.memory_pss_bytes"), None);
}

#[test]
fn unreadable_pss_is_recorded_as_a_state_and_the_rss_stays() {
    let mut host = FakeHost::new().unwrap();
    for (index, pid) in (200..203).enumerate() {
        let mut spec = ProcessSpec::new(pid, 1, "svc");
        spec.rss_pages = 1_000 * (u64::try_from(index).unwrap() + 1);
        spec.pss_kib = Some(100);
        spec.write(&mut host).unwrap();
    }
    if !host.denial_is_effective() {
        return;
    }
    host.deny("proc/202/smaps_rollup").unwrap();
    let mut scanner = Scanner::new(settings(|s| {
        s.top_k = 3;
        s.pss = 2;
    }));
    let round = run(&mut scanner, &host, 0);
    assert_eq!(
        signal_state(&round.notes, "process.memory_pss_bytes"),
        Some(CapabilityState::Degraded)
    );
    assert_eq!(series(&round.samples, "process.memory_pss_bytes").len(), 1);
    assert_eq!(series(&round.samples, "process.memory_rss_bytes").len(), 3);
    host.deny("proc/201/smaps_rollup").unwrap();
    let round = run(&mut scanner, &host, 10);
    assert_eq!(
        signal_state(&round.notes, "process.memory_pss_bytes"),
        Some(CapabilityState::Denied)
    );
    assert_eq!(series(&round.samples, "process.memory_pss_bytes").len(), 0);
    assert_eq!(series(&round.samples, "process.memory_rss_bytes").len(), 3);
}

#[test]
fn input_output_rates_and_open_files_come_from_the_detail_tier() {
    let mut host = FakeHost::new().unwrap();
    for (index, pid) in (300..306).enumerate() {
        let mut spec = ProcessSpec::new(pid, 1, "db");
        spec.fds = (0..=index).map(|n| FdTarget::Pipe(u64::try_from(n).unwrap())).collect();
        spec.read_bytes = Some(0);
        spec.write_bytes = Some(0);
        spec.write(&mut host).unwrap();
    }
    let mut scanner = Scanner::new(settings(|s| s.top_k = 2));
    run(&mut scanner, &host, 0);
    for (index, pid) in (300..306).enumerate() {
        let mut spec = ProcessSpec::new(pid, 1, "db");
        spec.fds = (0..=index).map(|n| FdTarget::Pipe(u64::try_from(n).unwrap())).collect();
        spec.read_bytes = Some(1_000 * (u64::try_from(index).unwrap() + 1));
        spec.write_bytes = Some(500);
        spec.write(&mut host).unwrap();
    }
    let round = run(&mut scanner, &host, 10);
    let read = series(&round.samples, "process.io_read_bytes_per_second");
    assert_eq!(read.iter().map(|x| x.0).collect::<Vec<_>>(), [305, 304]);
    assert!((read[0].1 - 600.0).abs() < 1e-9);
    let write = series(&round.samples, "process.io_write_bytes_per_second");
    assert_eq!(write.len(), 2);
    assert!((write[0].1 - 50.0).abs() < 1e-9);
    let files = series(&round.samples, "process.open_files");
    assert_eq!(files.iter().map(|x| (x.0, x.1)).collect::<Vec<_>>(), [(305, 6.0), (304, 5.0)]);
}

#[test]
fn unreadable_input_output_is_a_denied_state_not_a_zero() {
    let mut host = FakeHost::new().unwrap();
    for pid in 300..303 {
        spawn(&mut host, pid, "db", 0, 10);
    }
    if !host.denial_is_effective() {
        return;
    }
    for pid in 300..303 {
        host.deny(format!("proc/{pid}/io")).unwrap();
    }
    let mut scanner = Scanner::new(settings(|_| {}));
    let round = run(&mut scanner, &host, 0);
    for name in ["process.io_read_bytes_per_second", "process.io_write_bytes_per_second"] {
        assert_eq!(signal_state(&round.notes, name), Some(CapabilityState::Denied), "{name}");
        assert_eq!(series(&round.samples, name).len(), 0);
    }
    assert_eq!(signal_state(&round.notes, "process.open_files"), None);
}

#[test]
fn only_growing_memory_is_reported_as_growth() {
    let mut host = FakeHost::new().unwrap();
    spawn(&mut host, 400, "leaky", 0, 1_000);
    spawn(&mut host, 401, "steady", 0, 1_000);
    spawn(&mut host, 402, "shrinking", 0, 1_000);
    let mut scanner = Scanner::new(settings(|_| {}));
    run(&mut scanner, &host, 0);
    spawn(&mut host, 400, "leaky", 0, 1_500);
    spawn(&mut host, 402, "shrinking", 0, 500);
    let round = run(&mut scanner, &host, 10);
    let growth = series(&round.samples, "process.memory_growth_bytes_per_second");
    assert_eq!(growth.len(), 1);
    assert_eq!(growth[0].0, 400);
    assert!((growth[0].1 - 500.0 * 4096.0 / 10.0).abs() < 1e-6, "{}", growth[0].1);
}

#[test]
fn a_reused_pid_starts_over_and_inherits_nothing() {
    let mut host = FakeHost::new().unwrap();
    let mut old = ProcessSpec::new(500, 1, "old");
    old.user_ticks = 50_000;
    old.start_ticks = 1_000;
    old.write(&mut host).unwrap();
    let mut scanner = Scanner::new(settings(|_| {}));
    run(&mut scanner, &host, 0);
    let mut fresh = ProcessSpec::new(500, 1, "new");
    fresh.user_ticks = 10;
    fresh.start_ticks = 2_000;
    fresh.write(&mut host).unwrap();
    let round = run(&mut scanner, &host, 10);
    assert_eq!(series(&round.samples, "process.cpu_cores").len(), 0);
    let records = &process_scan(&round).records;
    assert_eq!(records[0].key.started, 2_000);
    assert_eq!(records[0].name, "new");
    let mut busy = fresh.clone();
    busy.user_ticks = 10 + clock_ticks_per_second() * 10;
    busy.write(&mut host).unwrap();
    let round = run(&mut scanner, &host, 20);
    let cpu = series(&round.samples, "process.cpu_cores");
    assert_eq!(cpu.len(), 1);
    assert!((cpu[0].1 - 1.0).abs() < 1e-9);
}

#[test]
fn the_process_scan_carries_identity_parent_state_and_cgroup() {
    let mut host = FakeHost::new().unwrap();
    let mut spec = ProcessSpec::new(600, 42, "api server");
    spec.state = 'D';
    spec.cgroup = "/system.slice/api.service".to_owned();
    spec.write(&mut host).unwrap();
    let mut scanner = Scanner::new(settings(|_| {}));
    let round = run(&mut scanner, &host, 0);
    let scan = process_scan(&round);
    assert_eq!(scan.records.len(), 1);
    let record = &scan.records[0];
    assert_eq!((record.key.pid, record.key.started), (600, 1_600));
    assert_eq!(record.parent, Some(42));
    assert_eq!(record.state, 'D');
    assert_eq!(record.name, "api_server");
    assert_eq!(record.cgroup.as_deref(), Some("/system.slice/api.service"));
    assert_eq!(scan.listing, Listing::Complete(vec![600]));
    assert_eq!(scan.completeness, Completeness::Complete);
}

#[test]
fn processes_that_exit_are_forgotten_when_the_listing_is_complete() {
    let mut host = FakeHost::new().unwrap();
    spawn(&mut host, 700, "a", 0, 10);
    spawn(&mut host, 701, "b", 0, 10);
    let mut scanner = Scanner::new(settings(|_| {}));
    run(&mut scanner, &host, 0);
    assert_eq!(scanner.tracked_len(), 2);
    host.remove("proc/700").unwrap();
    let round = run(&mut scanner, &host, 10);
    assert_eq!(scanner.tracked_len(), 1);
    assert_eq!(process_scan(&round).listing, Listing::Complete(vec![701]));
}

#[test]
fn between_passes_nothing_is_read_and_the_capability_notes_are_repeated() {
    let mut host = FakeHost::new().unwrap();
    for pid in 300..303 {
        spawn(&mut host, pid, "db", 0, 10);
    }
    if !host.denial_is_effective() {
        return;
    }
    for pid in 300..303 {
        host.deny(format!("proc/{pid}/io")).unwrap();
    }
    let mut scanner = Scanner::new(settings(|s| s.every = 3));
    let first = run(&mut scanner, &host, 0);
    assert_ne!(first.samples.len(), 0);
    for second in [10, 20] {
        let skipped = run(&mut scanner, &host, second);
        assert_eq!(skipped.samples.len(), 0);
        assert_eq!(skipped.scans.len(), 0);
        assert_eq!(
            signal_state(&skipped.notes, "process.io_read_bytes_per_second"),
            Some(CapabilityState::Denied)
        );
    }
    let again = run(&mut scanner, &host, 30);
    assert_ne!(again.samples.len(), 0);
    assert_eq!(scanner.last().pass, 2);
}

#[test]
fn a_leader_stays_until_it_is_clearly_overtaken() {
    let mut host = FakeHost::new().unwrap();
    let ticks = clock_ticks_per_second();
    spawn(&mut host, 800, "a", 0, 10);
    spawn(&mut host, 801, "b", 0, 10);
    let mut scanner = Scanner::new(settings(|s| s.top_k = 1));
    run(&mut scanner, &host, 0);
    spawn(&mut host, 800, "a", 10 * ticks, 10);
    spawn(&mut host, 801, "b", 5 * ticks, 10);
    let round = run(&mut scanner, &host, 10);
    assert_eq!(series(&round.samples, "process.cpu_cores")[0].0, 800);
    spawn(&mut host, 800, "a", 20 * ticks, 10);
    spawn(&mut host, 801, "b", 16 * ticks, 10);
    let round = run(&mut scanner, &host, 20);
    assert_eq!(series(&round.samples, "process.cpu_cores")[0].0, 800);
    spawn(&mut host, 800, "a", 30 * ticks, 10);
    spawn(&mut host, 801, "b", 36 * ticks, 10);
    let round = run(&mut scanner, &host, 30);
    assert_eq!(series(&round.samples, "process.cpu_cores")[0].0, 801);
}

#[test]
fn the_read_budget_bounds_every_pass_and_rotation_reaches_every_process() {
    let mut host = FakeHost::new().unwrap();
    for pid in 1..=3_000 {
        light(&mut host, pid);
    }
    let mut scanner = Scanner::new(settings(|s| {
        s.max_reads = 1_000;
        s.detail = 0;
        s.pss = 0;
    }));
    for pass in 0..30_u64 {
        let round = run(&mut scanner, &host, pass * 10);
        let last = scanner.last();
        assert!(last.reads <= 1_000, "pass {pass}: {} reads", last.reads);
        assert_eq!(gauge(&round.samples, "process.scan_reads"), Some(count_as_f64(last.reads)));
        let coverage = gauge(&round.samples, "process.scan_coverage_percent").unwrap();
        assert!(coverage < 100.0);
        assert!(degraded(&round.notes).unwrap().contains("examined"));
        if scanner.tracked_len() == 3_000 {
            return;
        }
    }
    panic!("only {} of 3000 processes were reached in 30 passes", scanner.tracked_len());
}

#[test]
fn a_zero_time_budget_reads_nothing_and_says_so() {
    let mut host = FakeHost::new().unwrap();
    spawn(&mut host, 900, "a", 0, 10);
    let mut scanner = Scanner::new(settings(|s| s.time_budget = Duration::ZERO));
    let round = run(&mut scanner, &host, 0);
    assert_eq!(round.samples.len(), 0);
    let scan = process_scan(&round);
    assert_eq!(scan.listing, Listing::Truncated);
    assert_eq!(scan.records.len(), 0);
    assert!(degraded(&round.notes).unwrap().contains("time budget"));
    assert_eq!(scanner.tracked_len(), 0);
}

#[test]
fn a_missing_process_directory_is_reported_not_crashed_on() {
    let host = FakeHost::new().unwrap();
    let mut scanner = Scanner::new(settings(|_| {}));
    let round = run(&mut scanner, &host, 0);
    assert_eq!(round.samples.len(), 0);
    let scan = process_scan(&round);
    assert!(matches!(scan.listing, Listing::Unavailable(_)));
    assert!(matches!(scan.completeness, Completeness::Unavailable { .. }));
    assert!(degraded(&round.notes).is_some());
}

fn plain_entries(host: &FakeHost, pids: std::ops::RangeInclusive<u32>) {
    for pid in pids {
        File::create(host.path(format!("proc/{pid}"))).unwrap();
    }
}

#[test]
fn one_hundred_thousand_processes_stay_inside_the_read_series_and_time_budgets() {
    let mut host = FakeHost::new().unwrap();
    host.create_dir("proc").unwrap();
    plain_entries(&host, 1_501..=100_000);
    for pid in 1..=1_500 {
        light(&mut host, pid);
    }
    let mut scanner = Scanner::new(settings(|s| {
        s.detail = 0;
        s.pss = 0;
    }));
    let bound = scanner.settings.series_bound();
    for pass in 0..3_u64 {
        let started = std::time::Instant::now();
        let round = run(&mut scanner, &host, pass * 10);
        let elapsed = started.elapsed();
        let last = scanner.last();
        assert_eq!(last.listed, 100_000);
        assert!(last.reads <= 4_096, "{} reads", last.reads);
        assert!(last.stat.ok <= 2_048);
        assert!(round.samples.len() <= bound, "{} series", round.samples.len());
        assert_eq!(gauge(&round.samples, "process.count"), Some(100_000.0));
        assert!(gauge(&round.samples, "process.scan_coverage_percent").unwrap() < 5.0);
        let scan = process_scan(&round);
        assert!(matches!(scan.completeness, Completeness::Partial { total: 100_000, .. }));
        assert!(matches!(&scan.listing, Listing::Complete(pids) if pids.len() == 100_000));
        assert!(elapsed < Duration::from_secs(10), "{elapsed:?}");
    }
    let mut hurried = Scanner::new(settings(|s| {
        s.detail = 0;
        s.pss = 0;
        s.time_budget = Duration::from_millis(1);
    }));
    let started = std::time::Instant::now();
    let round = run(&mut hurried, &host, 0);
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    assert!(hurried.last().listed < 100_000);
    assert_eq!(gauge(&round.samples, "process.count"), None);
    assert_eq!(process_scan(&round).listing, Listing::Truncated);
    assert!(degraded(&round.notes).unwrap().contains("stopped at"));
}

#[test]
fn a_listing_cut_short_cannot_end_processes_and_hides_the_total() {
    let mut host = FakeHost::new().unwrap();
    host.create_dir("proc").unwrap();
    for pid in 1..=50 {
        light(&mut host, pid);
    }
    let mut scanner = Scanner::new(settings(|s| s.max_listed = 1_000));
    let round = run(&mut scanner, &host, 0);
    assert_eq!(gauge(&round.samples, "process.count"), Some(50.0));
    let mut small = Scanner::new(settings(|s| s.max_listed = 1_000));
    let mut cut = small.settings.clone();
    cut.max_listed = 10;
    small = Scanner::new(cut);
    let round = run(&mut small, &host, 0);
    assert_eq!(gauge(&round.samples, "process.count"), None);
    let scan = process_scan(&round);
    assert_eq!(scan.listing, Listing::Truncated);
    assert!(matches!(scan.completeness, Completeness::Capped { .. }));
    assert!(degraded(&round.notes).unwrap().contains("stopped at"));
}

#[test]
fn processes_beyond_the_tracking_cap_are_still_recorded_but_not_ranked() {
    let mut host = FakeHost::new().unwrap();
    for pid in 1..=40 {
        light(&mut host, pid);
    }
    let mut scanner = Scanner::new(settings(|s| s.max_tracked = 16));
    let round = run(&mut scanner, &host, 0);
    assert_eq!(scanner.tracked_len(), 16);
    assert_eq!(process_scan(&round).records.len(), 40);
    assert!(degraded(&round.notes).unwrap().contains("max_tracked"));
}

#[test]
fn the_series_count_never_exceeds_the_documented_bound() {
    let mut host = FakeHost::new().unwrap();
    let mut rng = Rng::new(7);
    let ticks = clock_ticks_per_second();
    let mut scanner = Scanner::new(settings(|s| s.top_k = 4));
    let bound = scanner.settings.series_bound();
    for round_index in 0..6_u64 {
        for pid in 1..=400 {
            let mut spec = ProcessSpec::new(pid, 1, "p");
            spec.user_ticks = round_index * ticks * (1 + rng.below(20));
            spec.rss_pages = 100 + rng.below(100_000);
            spec.threads = u32::try_from(1 + rng.below(500)).unwrap();
            spec.fds = (0..rng.below(30)).map(FdTarget::Pipe).collect();
            spec.read_bytes = Some(round_index * 10_000 * rng.below(50));
            spec.write_bytes = Some(round_index * 10_000 * rng.below(50));
            spec.pss_kib = Some(spec.rss_pages * 2);
            spec.write(&mut host).unwrap();
        }
        let round = run(&mut scanner, &host, round_index * 10);
        assert!(round.samples.len() <= bound, "{} > {bound}", round.samples.len());
        assert!(scanner.last().emitted <= 8 * 4);
    }
}

struct Truth {
    start: u64,
    ticks: u64,
    previous: Option<u64>,
    scanned: bool,
}

#[test]
fn rates_always_belong_to_the_process_that_earned_them_even_when_pids_are_reused() {
    let ticks_per_second = clock_ticks_per_second();
    for seed in 0..25_u64 {
        let mut rng = Rng::new(seed);
        let mut host = FakeHost::new().unwrap();
        let mut scanner = Scanner::new(settings(|s| {
            s.top_k = 64;
            s.detail = 0;
            s.pss = 0;
        }));
        let mut live: BTreeMap<u32, Truth> = BTreeMap::new();
        let mut births = 0_u64;
        for round_index in 0..40_u64 {
            for pid in live.keys().copied().collect::<Vec<_>>() {
                if rng.chance(0.15) {
                    host.remove(format!("proc/{pid}")).unwrap();
                    live.remove(&pid);
                }
            }
            for _ in 0..rng.below(5) {
                let pid = u32::try_from(1 + rng.below(30)).unwrap();
                if live.contains_key(&pid) {
                    continue;
                }
                births += 1;
                let ticks = rng.below(100_000);
                live.insert(
                    pid,
                    Truth { start: 1_000 + births, ticks, previous: None, scanned: false },
                );
            }
            for (pid, truth) in &mut live {
                let advance = rng.below(2_000);
                truth.previous = truth.scanned.then_some(truth.ticks);
                truth.ticks += advance;
                let mut spec = ProcessSpec::new(*pid, 1, "p");
                spec.start_ticks = truth.start;
                spec.user_ticks = truth.ticks;
                spec.write(&mut host).unwrap();
            }
            let round = run(&mut scanner, &host, round_index * 10);
            let mut emitted: BTreeMap<u32, (u64, f64)> = BTreeMap::new();
            for sample in round.samples.iter().filter(|s| s.metric.name() == "process.cpu_cores") {
                let pid: u32 = sample.labels.get("pid").unwrap().parse().unwrap();
                let start: u64 = sample.labels.get("start").unwrap().parse().unwrap();
                emitted.insert(pid, (start, sample.value));
            }
            for (pid, (start, value)) in &emitted {
                let truth = live.get(pid).unwrap_or_else(|| panic!("seed {seed}: {pid} is dead"));
                assert_eq!(*start, truth.start, "seed {seed} round {round_index} pid {pid}");
                let previous = truth.previous.unwrap_or_else(|| panic!("seed {seed}: no history"));
                let expected =
                    lossy_f64(truth.ticks - previous) / lossy_f64(ticks_per_second) / 10.0;
                assert!((value - expected).abs() < 1e-9, "seed {seed} pid {pid}");
            }
            for (pid, truth) in &mut live {
                let rated = truth.previous.is_some_and(|previous| truth.ticks > previous);
                assert_eq!(
                    emitted.contains_key(pid),
                    rated,
                    "seed {seed} round {round_index} pid {pid}"
                );
                truth.scanned = true;
            }
        }
    }
}

#[test]
fn a_slow_smaps_rollup_read_takes_the_process_out_of_the_pss_tier_and_says_so() {
    let mut host = FakeHost::new().unwrap();
    for (index, pid) in (200..203).enumerate() {
        let mut spec = ProcessSpec::new(pid, 1, "svc");
        spec.rss_pages = 1_000 * (u64::try_from(index).unwrap() + 1);
        spec.pss_kib = Some(spec.rss_pages * 3);
        spec.write(&mut host).unwrap();
    }
    let mut scanner = Scanner::new(settings(|s| {
        s.top_k = 3;
        s.pss = 1;
    }))
    .with_slow_pss(Duration::ZERO);
    let first = run(&mut scanner, &host, 0);
    let weighed = series(&first.samples, "process.memory_pss_bytes");
    assert_eq!(weighed.iter().map(|x| x.0).collect::<Vec<_>>(), [202]);
    let state = signal_state(&first.notes, "process.memory_pss_bytes");
    assert_eq!(state, Some(CapabilityState::Degraded));
    let detail = first
        .notes
        .iter()
        .find_map(|note| match note {
            Note::Signal { key, reason, .. } if key.name() == "process.memory_pss_bytes" => {
                Some(reason.detail.clone())
            }
            _ => None,
        })
        .unwrap();
    assert!(detail.contains("took longer than"), "{detail}");
    let second = run(&mut scanner, &host, 10);
    let next = series(&second.samples, "process.memory_pss_bytes");
    assert_eq!(next.iter().map(|x| x.0).collect::<Vec<_>>(), [201]);
    assert_eq!(series(&second.samples, "process.memory_rss_bytes").len(), 3);
}

#[test]
fn a_detail_tier_cut_short_by_the_read_cap_is_reported_as_a_limit_on_its_series() {
    let mut host = FakeHost::new().unwrap();
    for pid in 100..140 {
        spawn(&mut host, pid, "worker", 0, 10);
    }
    let mut scanner = Scanner::new(settings(|s| {
        s.max_reads = 16;
        s.top_k = 8;
        s.detail = 16;
        s.pss = 0;
    }));
    let mut limited = false;
    let mut seen = Vec::new();
    for step in 0..12 {
        let round = run(&mut scanner, &host, step * 10);
        let reads = gauge(&round.samples, "process.scan_reads").unwrap();
        assert!(reads <= 16.0, "{reads}");
        let last = scanner.last();
        seen.push((step, last.detail_planned, last.detail_skipped, last.stat.ok));
        limited |= ["process.io_read_bytes_per_second", "process.open_files"]
            .iter()
            .all(|metric| signal_state(&round.notes, metric) == Some(CapabilityState::Degraded));
    }
    assert!(limited, "{seen:?}");
}
