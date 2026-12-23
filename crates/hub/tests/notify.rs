#![cfg(feature = "notify")]
#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::{Value, json};
use support::{Env, incident, plain_agent, settings, wait_for};
use sysora_agent::Sink;
use sysora_hub::{Hub, HubSettings};
use sysora_observers::IncidentChange;
use tempfile::TempDir;

struct Hook {
    address: SocketAddr,
    bodies: Arc<Mutex<Vec<Value>>>,
}

impl Hook {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let bodies = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&bodies);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let seen = Arc::clone(&seen);
                thread::spawn(move || serve(stream, &seen));
            }
        });
        Self { address, bodies }
    }

    fn count(&self) -> usize {
        self.bodies.lock().unwrap().len()
    }

    fn body(&self, index: usize) -> Value {
        self.bodies.lock().unwrap()[index].clone()
    }
}

fn serve(mut stream: TcpStream, seen: &Mutex<Vec<Value>>) {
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
    let head = String::from_utf8_lossy(&data[..head_end]).to_ascii_lowercase();
    let length = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length:"))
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
        seen.lock().unwrap().push(value);
    }
    let _ =
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
}

fn notify_table(address: SocketAddr) -> toml::Table {
    toml::from_str(&format!(
        "[[channels]]\nname = \"hook\"\nkind = \"webhook\"\nurl = \"http://{address}/hook\"\nallow = [\"hooks.example.com\"]\nretry_backoff = \"10ms\"\n"
    ))
    .unwrap()
}

fn env_with(hook: &Hook) -> Env {
    let table = notify_table(hook.address);
    Env::with(move |settings| settings.notify = Some(table))
}

#[test]
fn an_incident_is_announced_once_and_so_is_its_resolution() {
    let hook = Hook::start();
    let env = env_with(&hook);
    let (identity, _) = env.enroll_host("acme", "node-1");
    let mut parts = plain_agent(&env, &identity, "node-1");
    parts.sink.publish(&[incident("boot-1", 1, "memory-1000", IncidentChange::Opened)]).unwrap();
    wait_for("the first notification", || hook.count() == 1);
    parts.sink.publish(&[incident("boot-1", 2, "memory-1000", IncidentChange::Updated)]).unwrap();
    wait_for("the update", || env.records("acme") == 2);
    parts.sink.publish(&[incident("boot-1", 3, "memory-1000", IncidentChange::Resolved)]).unwrap();
    wait_for("the resolution", || hook.count() == 2);
    let (opened, resolved) = (hook.body(0), hook.body(1));
    assert_eq!(
        (opened["event"].as_str(), resolved["event"].as_str()),
        (Some("opened"), Some("resolved"))
    );
    assert_eq!(opened["tenant"], "acme");
    assert_eq!(opened["host"]["name"], "node-1");
    assert_eq!(opened["incident"]["id"], "memory-1000");
    assert_eq!(opened["incident"]["domain"], "memory");
    assert_eq!(opened["incident"]["severity"], "warning");
    assert_eq!(resolved["incident"]["resolved_at_ms"], 5_000);
    let (code, status) = env.api("GET", "/v1/notify", None);
    assert_eq!(code, 200, "{status}");
    let channel = &status["channels"][0];
    assert_eq!(channel["name"], "hook");
    assert_eq!((channel["sent"].as_u64(), channel["deduplicated"].as_u64()), (Some(2), Some(1)));
    assert_eq!(channel["failed"], 0);
    parts.uplink.stop();
}

#[test]
fn a_resent_record_does_not_notify_twice() {
    let hook = Hook::start();
    let env = env_with(&hook);
    let (identity, _) = env.enroll_host("acme", "node-1");
    let mut first = plain_agent(&env, &identity, "node-1");
    first.sink.publish(&[incident("boot-1", 1, "memory-1000", IncidentChange::Opened)]).unwrap();
    wait_for("the notification", || hook.count() == 1);
    first.uplink.stop();
    let mut second = plain_agent(&env, &identity, "node-1");
    second.sink.publish(&[incident("boot-1", 1, "memory-1000", IncidentChange::Opened)]).unwrap();
    wait_for("the duplicate acknowledgement", || second.uplink.stats().duplicates == 1);
    assert_eq!(hook.count(), 1);
    second.uplink.stop();
}

#[test]
fn the_test_endpoint_sends_through_the_configured_channel_and_reports() {
    let hook = Hook::start();
    let env = env_with(&hook);
    let (code, sent) = env.api("POST", "/v1/notify/test", Some(json!({"channel": "hook"})));
    assert_eq!(code, 200, "{sent}");
    assert_eq!((sent["delivered"].as_bool(), sent["status"].as_u64()), (Some(true), Some(200)));
    assert_eq!(hook.count(), 1);
    assert_eq!(hook.body(0)["event"], "test");
    let (code, dry) =
        env.api("POST", "/v1/notify/test", Some(json!({"channel": "hook", "dry_run": true})));
    assert_eq!(code, 200, "{dry}");
    assert_eq!((dry["dry_run"].as_bool(), dry["delivered"].as_bool()), (Some(true), Some(false)));
    assert!(dry["rendered"].as_str().unwrap().contains("sysora.notification/1"));
    assert_eq!(hook.count(), 1);
    let (code, unknown) = env.api("POST", "/v1/notify/test", Some(json!({"channel": "nope"})));
    assert_eq!(code, 404, "{unknown}");
    assert!(unknown["error"].as_str().unwrap().contains("nope"));
    let (code, _) = env.api("POST", "/v1/notify/test", Some(json!({})));
    assert_eq!(code, 400);
    let (code, vague) =
        env.api("POST", "/v1/notify/test", Some(json!({"channel": "hook", "dry_run": "yes"})));
    assert_eq!(code, 400, "{vague}");
    assert_eq!(hook.count(), 1);
}

#[test]
fn without_a_notify_table_the_endpoints_say_so() {
    let env = Env::new();
    for (method, target, body) in
        [("GET", "/v1/notify", None), ("POST", "/v1/notify/test", Some(json!({"channel": "hook"})))]
    {
        let (code, answer) = env.api(method, target, body);
        assert_eq!(code, 404, "{answer}");
        assert!(answer["error"].as_str().unwrap().contains("no notification channels"), "{answer}");
    }
}

#[test]
fn the_notify_table_is_validated_before_the_hub_starts() {
    let dir = TempDir::new().unwrap();
    let broken: toml::Table = toml::from_str(
        "[[channels]]\nname = \"hook\"\nkind = \"webhook\"\nurl = \"https://hooks.example.com/secret-path\"\nallow = [\"other.example.com\"]\n",
    )
    .unwrap();
    let mut hub_settings: HubSettings = settings(dir.path());
    hub_settings.notify = Some(broken);
    let error = Hub::start(hub_settings.clone()).unwrap_err().to_string();
    assert!(error.contains("hook") && error.contains("allowlist"), "{error}");
    assert!(!error.contains("secret-path"), "{error}");
    let unresolved: toml::Table = toml::from_str(
        "[[channels]]\nname = \"hook\"\nkind = \"webhook\"\nurl = \"http://127.0.0.1:9/hook\"\nallow = [\"hooks.example.com\"]\ntoken_ref = \"env:SYSORA_HUB_TEST_TOKEN_THAT_IS_NOT_SET\"\n",
    )
    .unwrap();
    hub_settings.notify = Some(unresolved);
    let error = Hub::start(hub_settings).unwrap_err().to_string();
    assert!(error.contains("hook") && error.contains("token_ref"), "{error}");
}
