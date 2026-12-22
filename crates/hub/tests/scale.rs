#![allow(clippy::unwrap_used, clippy::panic, clippy::print_stdout)]

mod support;

use std::fs;
use std::time::Instant;

use support::{Env, case, finding, plain_agent, producer, wait_for};
use sysora_agent::{
    Agent, Config, ModelsConfig, Outbound, Record, Sink, StatusConfig, StatusReport,
};
use sysora_telemetry::Timestamp;

const TICKS_PER_SECOND: u32 = 100;
const BATCH: usize = 25;

fn setting(name: &str, default: usize) -> usize {
    std::env::var(name).ok().and_then(|value| value.parse().ok()).unwrap_or(default)
}

fn status_kib(key: &str) -> u64 {
    fs::read_to_string("/proc/self/status")
        .unwrap_or_default()
        .lines()
        .find_map(|line| line.strip_prefix(key)?.trim().strip_suffix("kB")?.trim().parse().ok())
        .unwrap_or(0)
}

fn cpu_seconds() -> f64 {
    let stat = fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let tail = stat.rsplit_once(')').map_or("", |(_, tail)| tail);
    let fields: Vec<&str> = tail.split_whitespace().collect();
    let ticks: u64 =
        [11, 12].into_iter().filter_map(|index| fields.get(index)?.parse::<u64>().ok()).sum();
    f64::from(u32::try_from(ticks).unwrap_or(u32::MAX)) / f64::from(TICKS_PER_SECOND)
}

fn mib(kib: u64) -> f64 {
    f64::from(u32::try_from(kib).unwrap_or(u32::MAX)) / 1024.0
}

fn real_report(ticks: u64) -> StatusReport {
    let config = Config {
        sinks: Vec::new(),
        status: StatusConfig { enabled: false, ..StatusConfig::default() },
        models: ModelsConfig { enabled: false, ..ModelsConfig::default() },
        ..Config::default()
    };
    let mut agent = Agent::new(config).unwrap();
    for round in 0..ticks {
        agent.tick(Timestamp::from_unix_millis(1_700_000_000_000 + round * 10_000));
    }
    agent.status(Timestamp::from_unix_millis(1_700_000_000_000 + ticks * 10_000))
}

fn float(count: usize) -> f64 {
    f64::from(u32::try_from(count).unwrap_or(u32::MAX))
}

fn rate(count: usize, seconds: f64) -> f64 {
    float(count) / seconds
}

#[test]
#[ignore = "measurement: cargo test --release -p sysora-hub --test scale -- --ignored --nocapture"]
fn a_few_hundred_loopback_hosts_feed_one_hub() {
    let hosts = setting("SYSORA_SCALE_HOSTS", 300);
    let per_host = setting("SYSORA_SCALE_RECORDS", 200);
    let env = Env::with(|settings| {
        settings.max_connections = hosts + 64;
        settings.records_per_minute = u32::MAX;
    });
    let rss_before = status_kib("VmRSS:");
    let enrolling = Instant::now();
    let identities: Vec<_> =
        (0..hosts).map(|index| env.enroll_host("acme", &format!("node-{index}")).0).collect();
    let enrolled = enrolling.elapsed().as_secs_f64();
    let mut agents: Vec<_> = identities
        .iter()
        .enumerate()
        .map(|(index, identity)| plain_agent(&env, identity, &format!("node-{index}")))
        .collect();
    wait_for("every link", || agents.iter().all(|parts| parts.uplink.stats().connected()));
    let rss_linked = status_kib("VmRSS:");
    let cpu_linked = cpu_seconds();
    let started = Instant::now();
    let mut next = vec![1_u64; hosts];
    for _ in 0..per_host.div_ceil(BATCH) {
        for (parts, seq) in agents.iter_mut().zip(next.iter_mut()) {
            let batch: Vec<Record> =
                (0..BATCH as u64).map(|offset| finding("boot-1", *seq + offset)).collect();
            *seq += BATCH as u64;
            parts.sink.publish(&batch).unwrap();
        }
    }
    let total = hosts * per_host.div_ceil(BATCH) * BATCH;
    wait_for("every record", || env.records("acme") == total as u64);
    let ingest = started.elapsed().as_secs_f64();
    let cpu_ingest = cpu_seconds() - cpu_linked;
    println!("hosts={hosts} records_per_host={} records={total}", per_host.div_ceil(BATCH) * BATCH);
    println!("enrolment: {enrolled:.2} s for {hosts} hosts, {:.0} hosts/s", rate(hosts, enrolled));
    println!("ingest: {ingest:.2} s, {:.0} records/s", rate(total, ingest));
    println!(
        "process cpu during ingest: {cpu_ingest:.2} s, {:.0}% of one core",
        100.0 * cpu_ingest / ingest
    );
    println!(
        "process rss: {:.1} MiB before, {:.1} MiB linked, {:.1} MiB peak (hub and {hosts} simulated hosts together)",
        mib(rss_before),
        mib(rss_linked),
        mib(status_kib("VmHWM:"))
    );
    let duplicates: u64 = agents.iter().map(|parts| parts.uplink.stats().duplicates).sum();
    assert_eq!(duplicates, 0);
    for parts in agents {
        parts.uplink.stop();
    }
}

#[test]
#[ignore = "measurement: cargo test --release -p sysora-hub --test scale -- --ignored --nocapture"]
fn a_producer_call_costs_microseconds() {
    let calls = setting("SYSORA_SCALE_CALLS", 500);
    let env = Env::new();
    let (identity, host) = env.enroll_host("acme", "node-1");
    let mut parts = producer(&env, &identity, &env.hub.address().to_string(), "boot-1", "node-1");
    wait_for("the link", || parts.uplink.stats().connected());
    let status = real_report(5);
    let raw = serde_json::to_vec(&status).unwrap().len();
    let started = Instant::now();
    for round in 0..calls {
        let at = Timestamp::from_unix_millis(1_700_000_000_000 + round as u64);
        parts.outbound.status(&status, at);
    }
    let per_status = started.elapsed().as_secs_f64() * 1e6 / float(calls);
    wait_for("the last status", || {
        env.api("GET", &format!("/v1/hosts/status?tenant=acme&host={host}"), None).0 == 200
    });
    let stored = env.get(&format!("/v1/hosts/status?tenant=acme&host={host}"));
    let bytes = serde_json::to_vec(&stored["status"]).unwrap().len();
    println!(
        "status: {per_status:.0} us per call over {calls} calls, {raw} bytes of report, {bytes} bytes stored"
    );
    let large = case("memory-1", 0.9, 30_000);
    let cases = 50;
    let started = Instant::now();
    for round in 0..cases {
        let at = Timestamp::from_unix_millis(1_700_000_000_000 + round as u64);
        parts.outbound.case_file(&large, at);
    }
    let per_case = started.elapsed().as_secs_f64() * 1e6 / float(cases);
    println!("case file: {per_case:.0} us per call over {cases} calls, 30,000 bytes of text");
    parts.uplink.stop();
}
