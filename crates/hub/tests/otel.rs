#![cfg(feature = "otel")]
#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};
use support::{Env, due, finding, incident, plain_agent, producer, report, settings, wait_for};
use sysora_agent::{Outbound, Sink};
use sysora_hub::{Hub, HubSettings};
use sysora_observers::IncidentChange;
use sysora_telemetry::Timestamp;
use tempfile::TempDir;

struct Collector {
    address: SocketAddr,
    seen: Arc<Mutex<Vec<(String, Value)>>>,
}

impl Collector {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let shared = Arc::clone(&seen);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let shared = Arc::clone(&shared);
                thread::spawn(move || serve(stream, &shared));
            }
        });
        Self { address, seen }
    }

    fn requests(&self, path: &str) -> Vec<Value> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|(seen, _)| seen == path)
            .map(|(_, body)| body.clone())
            .collect()
    }

    fn logs(&self) -> Vec<Value> {
        self.requests("/v1/logs")
            .iter()
            .flat_map(|body| walk(&body["resourceLogs"], "scopeLogs", "logRecords"))
            .collect()
    }

    fn gauges(&self) -> Vec<Value> {
        self.requests("/v1/metrics")
            .iter()
            .flat_map(|body| walk(&body["resourceMetrics"], "scopeMetrics", "metrics"))
            .collect()
    }

    fn events(&self, name: &str) -> Vec<Value> {
        self.logs()
            .into_iter()
            .filter(|record| attribute(record, "event.name")["stringValue"] == name)
            .collect()
    }
}

fn walk(resources: &Value, scope: &str, leaf: &str) -> Vec<Value> {
    resources
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|resource| resource[scope].as_array().into_iter().flatten())
        .flat_map(|scope| scope[leaf].as_array().into_iter().flatten())
        .cloned()
        .collect()
}

fn attribute(item: &Value, key: &str) -> Value {
    item["attributes"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| entry["key"] == key)
        .map_or(Value::Null, |entry| entry["value"].clone())
}

fn serve(mut stream: TcpStream, seen: &Mutex<Vec<(String, Value)>>) {
    let mut data = Vec::new();
    let mut chunk = [0_u8; 4096];
    let head_end = loop {
        if let Some(position) = data.windows(4).position(|window| window == b"\r\n\r\n") {
            break position;
        }
        match stream.read(&mut chunk) {
            Ok(read) if read > 0 => data.extend_from_slice(&chunk[..read]),
            _ => return,
        }
    };
    let head = String::from_utf8_lossy(&data[..head_end]).into_owned();
    let path = head.split(' ').nth(1).unwrap_or_default().to_owned();
    let length = head
        .to_ascii_lowercase()
        .lines()
        .find_map(|line| line.strip_prefix("content-length:").map(str::to_owned))
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = data[head_end + 4..].to_vec();
    while body.len() < length {
        match stream.read(&mut chunk) {
            Ok(read) if read > 0 => body.extend_from_slice(&chunk[..read]),
            _ => return,
        }
    }
    if let Ok(value) = serde_json::from_slice(&body) {
        seen.lock().unwrap().push((path, value));
    }
    let _ =
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
}

fn table(collector: &Collector, extra: &str) -> toml::Table {
    toml::from_str(&format!(
        "endpoint = \"http://{}\"\nallow = [\"collector.example.com\"]\nflush_interval = \"500ms\"\nretry_backoff = \"10ms\"\n{extra}\n",
        collector.address
    ))
    .unwrap()
}

fn env_with(collector: &Collector, extra: &str) -> Env {
    let table = table(collector, extra);
    Env::with(move |settings| settings.otel = Some(table))
}

fn stats(env: &Env) -> Value {
    let (code, status) = env.api("GET", "/v1/otel", None);
    assert_eq!(code, 200, "{status}");
    status["export"].clone()
}

#[test]
fn findings_and_incidents_reach_the_collector_as_log_records() {
    let collector = Collector::start();
    let env = env_with(&collector, "");
    let (identity, host) = env.enroll_host("acme", "node-1");
    let mut parts = plain_agent(&env, &identity, "node-1");
    parts
        .sink
        .publish(&[
            finding("boot-1", 1),
            incident("boot-1", 2, "memory-1000", IncidentChange::Opened),
        ])
        .unwrap();
    wait_for("both log records", || collector.logs().len() == 2);
    let findings = collector.events("sysora.finding");
    let incidents = collector.events("sysora.incident");
    assert_eq!((findings.len(), incidents.len()), (1, 1));
    let record = &findings[0];
    assert_eq!(record["severityNumber"], 13);
    assert_eq!(record["body"]["stringValue"], "memory.high_usage raised");
    assert_eq!(attribute(record, "sysora.tenant")["stringValue"], "acme");
    assert_eq!(attribute(record, "sysora.host.id")["stringValue"], json!(host));
    assert_eq!(attribute(record, "host.name")["stringValue"], "node-1");
    assert_eq!(attribute(record, "sysora.finding.rule")["stringValue"], "memory.high_usage");
    assert_eq!(attribute(record, "sysora.finding.observer")["stringValue"], "threshold");
    assert_eq!(attribute(record, "sysora.finding.domain")["stringValue"], "memory");
    assert_eq!(attribute(record, "sysora.finding.phase")["stringValue"], "raised");
    let record = &incidents[0];
    assert_eq!(record["severityNumber"], 13);
    assert_eq!(attribute(record, "sysora.incident.id")["stringValue"], "memory-1000");
    assert_eq!(attribute(record, "sysora.incident.domain")["stringValue"], "memory");
    assert_eq!(attribute(record, "sysora.incident.severity")["stringValue"], "warning");
    assert_eq!(attribute(record, "sysora.incident.change")["stringValue"], "opened");
    assert_eq!(attribute(record, "sysora.incident.opened_at_ms")["intValue"], "1000");
    assert_eq!(attribute(record, "sysora.incident.updated_at_ms")["intValue"], "1002");
    assert_eq!(attribute(record, "sysora.incident.resolved_at_ms"), Value::Null);
    parts.sink.publish(&[incident("boot-1", 3, "memory-1000", IncidentChange::Resolved)]).unwrap();
    wait_for("the resolution", || collector.events("sysora.incident").len() == 2);
    let resolved = &collector.events("sysora.incident")[1];
    assert_eq!(attribute(resolved, "sysora.incident.change")["stringValue"], "resolved");
    assert_eq!(attribute(resolved, "sysora.incident.resolved_at_ms")["intValue"], "5000");
    let counters = stats(&env);
    assert_eq!(counters["queued"], 3);
    assert_eq!(counters["failed"], 0);
    wait_for("the export counter", || stats(&env)["exported"] == 3);
    parts.uplink.stop();
}

#[test]
fn a_status_becomes_gauges() {
    let collector = Collector::start();
    let env = env_with(&collector, "");
    let (identity, _) = env.enroll_host("acme", "node-1");
    let mut parts = producer(&env, &identity, &env.hub.address().to_string(), "boot-1", "node-1");
    wait_for("the link", || parts.uplink.stats().connected());
    assert!(due(&mut parts));
    parts.outbound.status(&report(3), Timestamp::from_unix_millis(1_700_000_001_000));
    wait_for("the gauges", || collector.gauges().len() == 4);
    let gauges = collector.gauges();
    let find = |name: &str| gauges.iter().find(|gauge| gauge["name"] == name).unwrap().clone();
    let point = |name: &str| find(name)["gauge"]["dataPoints"][0].clone();
    assert_eq!(point("sysora.agent.up")["asInt"], "1");
    assert_eq!(point("sysora.agent.ticks")["asInt"], "3");
    assert_eq!(point("sysora.agent.incidents.open")["asInt"], "0");
    assert_eq!(find("sysora.agent.incidents.open")["unit"], "{incident}");
    let governor = point("sysora.agent.governor");
    assert_eq!(governor["asInt"], "1");
    assert_eq!(attribute(&governor, "sysora.governor.level")["stringValue"], "normal");
    assert_eq!(attribute(&governor, "sysora.tenant")["stringValue"], "acme");
    assert_eq!(attribute(&governor, "host.name")["stringValue"], "node-1");
    assert_eq!(point("sysora.agent.ticks")["timeUnixNano"], "1700000001000000000");
    parts.uplink.stop();
}

#[test]
fn the_signals_list_selects_what_is_exported() {
    let collector = Collector::start();
    let env = env_with(&collector, "signals = [\"incidents\"]");
    let (identity, _) = env.enroll_host("acme", "node-1");
    let mut parts = plain_agent(&env, &identity, "node-1");
    parts
        .sink
        .publish(&[
            finding("boot-1", 1),
            incident("boot-1", 2, "memory-1000", IncidentChange::Opened),
        ])
        .unwrap();
    wait_for("the incident", || collector.logs().len() == 1);
    assert_eq!(collector.events("sysora.finding"), Vec::<Value>::new());
    assert_eq!(collector.events("sysora.incident").len(), 1);
    assert_eq!(stats(&env)["queued"], 1);
    parts.uplink.stop();
}

#[test]
fn a_resent_record_is_not_exported_twice() {
    let collector = Collector::start();
    let env = env_with(&collector, "");
    let (identity, _) = env.enroll_host("acme", "node-1");
    let mut first = plain_agent(&env, &identity, "node-1");
    first.sink.publish(&[finding("boot-1", 1)]).unwrap();
    wait_for("the log record", || collector.logs().len() == 1);
    first.uplink.stop();
    let mut second = plain_agent(&env, &identity, "node-1");
    second.sink.publish(&[finding("boot-1", 1)]).unwrap();
    wait_for("the duplicate acknowledgement", || second.uplink.stats().duplicates == 1);
    assert_eq!(stats(&env)["queued"], 1);
    thread::sleep(Duration::from_millis(700));
    assert_eq!(collector.logs().len(), 1);
    second.uplink.stop();
}

#[test]
fn the_test_endpoint_delivers_and_a_dry_run_only_renders() {
    let collector = Collector::start();
    let env = env_with(&collector, "");
    let (code, sent) = env.api("POST", "/v1/otel/test", None);
    assert_eq!(code, 200, "{sent}");
    assert_eq!((sent["delivered"].as_bool(), sent["status"].as_u64()), (Some(true), Some(200)));
    let events = collector.events("sysora.test");
    assert_eq!(events.len(), 1);
    assert_eq!(attribute(&events[0], "sysora.test")["boolValue"], true);
    let (code, dry) = env.api("POST", "/v1/otel/test", Some(json!({"dry_run": true})));
    assert_eq!(code, 200, "{dry}");
    assert_eq!((dry["dry_run"].as_bool(), dry["delivered"].as_bool()), (Some(true), Some(false)));
    assert!(dry["rendered"].as_str().unwrap().contains("resourceLogs"));
    assert_eq!(collector.events("sysora.test").len(), 1);
    let (code, _) = env.api("POST", "/v1/otel/test", Some(json!({"dry_run": "yes"})));
    assert_eq!(code, 400);
}

#[test]
fn without_an_otel_table_the_endpoints_say_so() {
    let env = Env::new();
    for (method, target) in [("GET", "/v1/otel"), ("POST", "/v1/otel/test")] {
        let (code, answer) = env.api(method, target, None);
        assert_eq!(code, 404, "{answer}");
        assert!(answer["error"].as_str().unwrap().contains("not configured"), "{answer}");
    }
}

#[test]
fn the_otel_table_is_validated_before_the_hub_starts() {
    let dir = TempDir::new().unwrap();
    let broken: toml::Table = toml::from_str(
        "endpoint = \"https://collector.example.com/secret-path\"\nallow = [\"other.example.com\"]\n",
    )
    .unwrap();
    let mut hub_settings: HubSettings = settings(dir.path());
    hub_settings.otel = Some(broken);
    let error = Hub::start(hub_settings.clone()).unwrap_err().to_string();
    assert!(error.contains("[otel]") && error.contains("allowlist"), "{error}");
    assert!(!error.contains("secret-path"), "{error}");
    let unresolved: toml::Table = toml::from_str(
        "endpoint = \"http://127.0.0.1:9\"\nallow = [\"collector.example.com\"]\ntoken_ref = \"env:SYSORA_HUB_TEST_TOKEN_THAT_IS_NOT_SET\"\n",
    )
    .unwrap();
    hub_settings.otel = Some(unresolved);
    let error = Hub::start(hub_settings).unwrap_err().to_string();
    assert!(error.contains("[otel]") && error.contains("token_ref"), "{error}");
}
