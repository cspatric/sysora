use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use sysora_agent::{Agent, Config, ModelsConfig, SinkConfig, StatusConfig};
use sysora_host::HostPaths;
use sysora_telemetry::Timestamp;

const START: u64 = 1_700_000_000_000;
const ROUND_BUDGET: Duration = Duration::from_secs(5);

fn write(root: &Path, relative: &str, content: &str) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        assert!(fs::create_dir_all(parent).is_ok(), "cannot create {}", parent.display());
    }
    assert!(fs::write(&path, content).is_ok(), "cannot write {}", path.display());
}

fn populate(root: &Path, round: u64) {
    write(
        root,
        "proc/meminfo",
        "MemTotal: 1000000 kB\nMemAvailable: 600000 kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n",
    );
    write(root, "proc/loadavg", "0.10 0.10 0.10 1/100 1\n");
    write(root, "proc/uptime", &format!("{}.00 10.00\n", 5000 + round * 10));
    write(root, "sys/devices/system/cpu/online", "0-3\n");
    write(root, "proc/self/mounts", "/dev/sda1 / ext4 rw 0 0\n");
    write(
        root,
        "proc/stat",
        &format!(
            "cpu  {} 0 {} {} 0 0 0 0 0 0\nctxt {}\n",
            1000 + round * 100,
            500 + round * 50,
            8000 + round * 400,
            round * 1000
        ),
    );
}

fn config(root: &Path) -> Config {
    Config {
        paths: HostPaths::under(root),
        sinks: Vec::new(),
        status: StatusConfig { enabled: false, ..StatusConfig::default() },
        models: ModelsConfig { enabled: false, ..ModelsConfig::default() },
        ..Config::default()
    }
}

fn at(offset_seconds: i64) -> Timestamp {
    Timestamp::from_unix_millis(START.saturating_add_signed(offset_seconds * 1000))
}

#[test]
fn a_process_table_of_one_hundred_thousand_entries_does_not_slow_a_round() {
    let dir = tempfile::tempdir().unwrap();
    populate(dir.path(), 0);
    for pid in 1..=100_000_u32 {
        fs::create_dir_all(dir.path().join(format!("proc/{pid}"))).unwrap();
    }
    let mut agent = Agent::new(config(dir.path())).unwrap();
    for round in 0..3 {
        populate(dir.path(), round);
        let started = Instant::now();
        let report = agent.tick(at(i64::try_from(round).unwrap() * 10));
        assert!(started.elapsed() < ROUND_BUDGET, "round {round} took {:?}", started.elapsed());
        assert!(report.samples > 0);
    }
}

#[test]
fn cgroups_that_come_and_go_never_fail_a_round_or_exceed_the_cap() {
    let dir = tempfile::tempdir().unwrap();
    populate(dir.path(), 0);
    write(dir.path(), "sys/fs/cgroup/cgroup.controllers", "cpu memory pids\n");
    let mut settings = config(dir.path());
    settings.collectors.cgroup.paths = vec!["system.slice/job-*".to_owned()];
    settings.collectors.cgroup.max_cgroups = 8;
    let mut agent = Agent::new(settings).unwrap();
    for round in 0..40_u64 {
        populate(dir.path(), round);
        let group = dir.path().join("sys/fs/cgroup/system.slice");
        let _ = fs::remove_dir_all(&group);
        for index in 0..=(round % 20) {
            let name = format!("job-{}", round * 3 + index);
            write(
                dir.path(),
                &format!("sys/fs/cgroup/system.slice/{name}/memory.current"),
                "1000\n",
            );
            write(
                dir.path(),
                &format!("sys/fs/cgroup/system.slice/{name}/cpu.stat"),
                "usage_usec 1000\n",
            );
            write(dir.path(), &format!("sys/fs/cgroup/system.slice/{name}/pids.current"), "3\n");
        }
        let started = Instant::now();
        let report = agent.tick(at(i64::try_from(round).unwrap() * 10));
        assert!(started.elapsed() < ROUND_BUDGET);
        assert_eq!(report.observer_faults, 0);
    }
}

#[test]
fn a_clock_that_jumps_back_and_forward_does_not_stop_the_agent() {
    let dir = tempfile::tempdir().unwrap();
    populate(dir.path(), 0);
    let mut agent = Agent::new(config(dir.path())).unwrap();
    for (round, offset) in
        [0_i64, 10, 20, -3_600, -3_590, 86_400, 86_410, 86_410, 5].into_iter().enumerate()
    {
        populate(dir.path(), u64::try_from(round).unwrap());
        let report = agent.tick(at(offset));
        assert_eq!(report.observer_faults, 0, "round {round}");
    }
    assert_eq!(agent.ticks(), 9);
}

#[test]
fn a_sink_on_a_full_disk_is_counted_and_the_agent_keeps_going() {
    if !Path::new("/dev/full").exists() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mut settings = config(dir.path());
    settings.sinks =
        vec![SinkConfig::File { path: "/dev/full".into(), max_bytes: 1_000_000, keep: 1 }];
    let Ok(mut agent) = Agent::new(settings) else {
        return;
    };
    let mut errors = 0;
    for round in 0..5_u64 {
        populate(dir.path(), round);
        write(
            dir.path(),
            "proc/meminfo",
            "MemTotal: 1000000 kB\nMemAvailable: 10000 kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n",
        );
        errors += agent.tick(at(i64::try_from(round).unwrap() * 10)).sink_errors;
    }
    assert_eq!(agent.ticks(), 5);
    assert!(errors > 0, "a write to a full disk must be counted, not hidden");
}
