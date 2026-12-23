#![allow(clippy::unwrap_used, clippy::panic, clippy::too_many_lines)]

#[path = "../../sdk/tests/support/mod.rs"]
mod support;

use std::collections::BTreeMap;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;
use support::{Env, at, case, incident, member, producer, report, wait_for};
use sysora_agent::{Outbound, Sink};
use sysora_observers::IncidentChange;

const BATCH: usize = 40;
const WARM_RUNS: usize = 15;

struct Console(Child);

impl Drop for Console {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[derive(Default)]
struct Series {
    bytes: usize,
    total: Vec<f64>,
    hub: Vec<f64>,
    render: Vec<f64>,
}

fn median(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted[sorted.len() / 2]
}

fn maximum(values: &[f64]) -> f64 {
    values.iter().copied().fold(0.0, f64::max)
}

fn timing(head: &str, key: &str) -> f64 {
    head.lines()
        .find_map(|line| line.strip_prefix("Server-Timing: "))
        .and_then(|value| {
            value.split(',').find_map(|part| {
                part.trim()
                    .strip_prefix(key)
                    .and_then(|rest| rest.strip_prefix(";dur="))
                    .and_then(|number| number.parse::<f64>().ok())
            })
        })
        .unwrap_or(f64::NAN)
}

fn fetch(port: u16, path: &str) -> (u16, usize, String, f64) {
    let started = Instant::now();
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    write!(stream, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n")
        .unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    let elapsed = started.elapsed().as_secs_f64() * 1000.0;
    let split = raw.windows(4).position(|window| window == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, raw.len() - split - 4, head, elapsed)
}

fn memory(pid: u32) -> (u64, u64) {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let kilobytes = |key: &str| {
        status
            .lines()
            .find_map(|line| line.strip_prefix(key))
            .and_then(|rest| rest.trim().trim_end_matches("kB").trim().parse().ok())
            .unwrap_or(0)
    };
    (kilobytes("VmRSS:"), kilobytes("VmHWM:"))
}

fn populate(env: &Env, tenant: &str, count: usize) -> Vec<String> {
    let status = report(1);
    let mut hosts = Vec::new();
    let mut index = 0;
    while index < count {
        let end = (index + BATCH).min(count);
        let mut parts = Vec::new();
        for number in index..end {
            let name = format!("{tenant}-node-{number:04}");
            let (identity, host) = env.enroll_host(tenant, &name);
            let mut agent = producer(env, &identity, &name, "boot-1");
            wait_for("the link", || agent.uplink.stats().connected());
            wait_for("the status gate", || agent.outbound.status_due(Instant::now()));
            agent.outbound.status(&status, at(1_000));
            agent.outbound.case_file(&case(&format!("memory-{number}")), at(2_000));
            let members = vec![
                member(
                    "threshold",
                    "memory.high_usage",
                    "mem.used_percent",
                    "memory is high",
                    1_000,
                ),
                member(
                    "model",
                    "model.memory_pressure",
                    "model.score",
                    "the model score is high",
                    1_100,
                ),
            ];
            agent
                .sink
                .publish(&[
                    incident(
                        "boot-1",
                        1,
                        &format!("memory-{number}"),
                        IncidentChange::Opened,
                        members,
                    ),
                    incident(
                        "boot-1",
                        2,
                        &format!("disk-{number}"),
                        IncidentChange::Opened,
                        Vec::new(),
                    ),
                    incident(
                        "boot-1",
                        3,
                        &format!("disk-{number}"),
                        IncidentChange::Resolved,
                        Vec::new(),
                    ),
                ])
                .unwrap();
            hosts.push((number, host));
            parts.push(agent);
        }
        for (number, host) in &hosts[index..end] {
            wait_for("the resolved incident", || {
                let (status, value) = env.api(
                    "GET",
                    &format!("/v1/incidents?tenant={tenant}&host={host}&id=disk-{number}"),
                    None,
                );
                status == 200 && value["incidents"][0]["state"] == "resolved"
            });
            wait_for("the case file", || {
                env.api(
                    "GET",
                    &format!("/v1/cases?tenant={tenant}&host={host}&id=memory-{number}"),
                    None,
                )
                .0 == 200
            });
            wait_for("the status", || {
                env.api("GET", &format!("/v1/hosts/status?tenant={tenant}&host={host}"), None).0
                    == 200
            });
        }
        for agent in parts {
            agent.uplink.stop();
        }
        index = end;
    }
    hosts.into_iter().map(|(_, host)| host).collect()
}

fn start_console(binary: &PathBuf, env: &Env, tenant: &str) -> (Console, u16) {
    let mut child = Command::new(binary)
        .args(["hub", "console", "--socket"])
        .arg(env.socket())
        .args(["--tenant", tenant, "--listen", "127.0.0.1:0", "--format", "json"])
        .env_remove("SYSORA_CONFIG")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.as_mut().unwrap()).read_line(&mut line).unwrap();
    let announcement: Value = serde_json::from_str(&line).unwrap();
    let url = announcement["url"].as_str().unwrap();
    let port = url
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .rsplit(':')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    (Console(child), port)
}

fn measure(port: u16, path: &str) -> Series {
    let mut series = Series::default();
    let (status, bytes, _, _) = fetch(port, path);
    assert_eq!(status, 200, "{path}");
    series.bytes = bytes;
    for _ in 0..WARM_RUNS {
        let (status, bytes, head, total) = fetch(port, path);
        assert_eq!(status, 200, "{path}");
        assert_eq!(bytes, series.bytes, "{path}");
        series.total.push(total);
        series.hub.push(timing(&head, "hub"));
        series.render.push(timing(&head, "render"));
    }
    series
}

fn walk(port: u16) -> (usize, usize, f64) {
    let started = Instant::now();
    let (mut pages, mut bytes, mut path) = (0, 0, "/".to_owned());
    loop {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).unwrap();
        let text = String::from_utf8_lossy(&raw).into_owned();
        pages += 1;
        bytes += raw.len();
        let Some(next) = text.split("href=\"/?after=").nth(1) else {
            break;
        };
        path = format!("/?after={}", next.split('"').next().unwrap().replace("&amp;", "&"));
    }
    (pages, bytes, started.elapsed().as_secs_f64() * 1000.0)
}

#[test]
#[ignore = "fills a Hub with 1110 hosts through real enrollment and takes minutes; set SYSORA_BIN"]
fn the_pages_of_a_console_at_10_100_and_1000_hosts() {
    let binary =
        PathBuf::from(env::var_os("SYSORA_BIN").expect("set SYSORA_BIN to the sysora binary"));
    let hub = Env::new();
    let sizes = [("fleet10", 10_usize), ("fleet100", 100), ("fleet1000", 1000)];
    let mut hosts = BTreeMap::new();
    let filling = Instant::now();
    for (tenant, count) in sizes {
        hosts.insert(tenant, populate(&hub, tenant, count));
    }
    let filled = filling.elapsed().as_secs_f64();

    let mut out = String::new();
    writeln!(out, "filled 1110 hosts in {filled:.1} s").unwrap();
    for (tenant, count) in sizes {
        let ids = &hosts[tenant];
        let middle = ids[count / 2].clone();
        let middle_number = count / 2;
        let (console, port) = start_console(&binary, &hub, tenant);
        let pid = console.0.id();
        let (idle_rss, idle_peak) = memory(pid);
        let pages = [
            ("fleet", "/".to_owned()),
            ("host", format!("/hosts/{middle}")),
            ("incidents", "/incidents".to_owned()),
            ("open incidents", "/incidents?state=open".to_owned()),
            ("incident with case file", format!("/incidents/{middle}/memory-{middle_number}")),
        ];
        writeln!(out, "tenant {tenant} ({count} hosts)").unwrap();
        for (label, path) in pages {
            let series = measure(port, &path);
            writeln!(
                out,
                "  {label:<26} {:>8} bytes  total median {:>7.2} ms max {:>7.2} ms  hub median {:>7.2} ms  render median {:>6.2} ms max {:>6.2} ms",
                series.bytes,
                median(&series.total),
                maximum(&series.total),
                median(&series.hub),
                median(&series.render),
                maximum(&series.render),
            )
            .unwrap();
        }
        let (pages_walked, bytes_walked, millis) = walk(port);
        writeln!(
            out,
            "  whole fleet walk           {bytes_walked:>8} bytes in {pages_walked} pages, {millis:.1} ms"
        )
        .unwrap();
        let (rss, peak) = memory(pid);
        writeln!(
            out,
            "  console memory: idle {idle_rss} kB (peak {idle_peak} kB), after the requests {rss} kB (peak {peak} kB)"
        )
        .unwrap();
    }
    println!("{out}");
    if let Some(path) = env::var_os("MEASURE_OUT") {
        fs::write(path, out).unwrap();
    }
}
