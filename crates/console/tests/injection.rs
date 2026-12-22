#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::SocketAddr;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use common::{Reply, assert_headers, assert_no_invisible, assert_structure, encode, get_tcp};
use serde_json::{Value, json};
use sysora_console::{Console, ConsoleSettings, Listen};
use sysora_sdk::Client;
use tempfile::TempDir;

#[derive(Clone, Debug)]
enum Mode {
    Evil(String),
    Deep(usize),
    Wide(usize),
}

struct FakeHub {
    _dir: TempDir,
    socket: PathBuf,
    mode: Arc<Mutex<Mode>>,
    done: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Drop for FakeHub {
    fn drop(&mut self) {
        self.done.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let value = u8::from_str_radix(&text[index + 1..index + 3], 16).unwrap();
            out.push(value);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

fn params(target: &str) -> (String, BTreeMap<String, String>) {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let map = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (key.to_owned(), decode(value))
        })
        .collect();
    (path.to_owned(), map)
}

fn status_document(evil: &str) -> Value {
    json!({
        "version": evil,
        "running": true,
        "models": {"state": "invalid", "dir": evil, "error": evil},
        "store": {"series": 3, "rejected_by_series_limit": 0, "rejected_not_finite": 0, "rejected_out_of_order": 0},
        "collectors": [{"name": evil, "state": evil, "runs": 1, "failures": 0, "last_samples": 2, "last_error": evil}],
        "nested": {evil: [evil, {"k": evil}]},
    })
}

fn host_row(id: &str, evil: &str) -> Value {
    json!({
        "host_id": id, "name": evil, "last_seen_ms": 1_700_000_000_000_u64, "seconds_since_seen": 3,
        "agent_version": evil, "boot_id": evil, "resource": {evil: evil}, "clock_skew_ms": -5,
        "status": {"version": evil, "running": true, "ticks": 3, "updated_at": 1_700_000_000_000_u64,
                   "level": evil, "open_incidents": 1, "omitted": [evil]},
        "status_at_ms": 1_700_000_000_000_u64, "open_incidents": 1, "credential": evil, "connected": true
    })
}

fn member(evil: &str) -> Value {
    json!({"finding": format!("model/{evil}"), "rule": evil, "metric": evil, "labels": {evil: evil},
           "severity": evil, "summary": evil, "since": 1_700_000_000_000_u64,
           "cleared_at": null, "occurrences": 2, "last_raised_at": 1_700_000_001_000_u64})
}

fn incident_row(host: &str, id: &str, evil: &str) -> Value {
    json!({
        "host_id": host, "id": id, "domain": evil, "severity": evil,
        "opened_ms": 1_700_000_000_000_u64, "updated_ms": 1_700_000_001_000_u64, "resolved_ms": null,
        "received_ms": 1_700_000_002_000_u64, "state": "open",
        "detail": {"change": evil, "resource": {evil: evil},
                   "incident": {"id": id, "domain": evil, "severity": evil, "peak_severity": evil,
                                "opened_at": 1_700_000_000_000_u64, "updated_at": 1_700_000_001_000_u64,
                                "resolved_at": null, "members": [member(evil), member("plain")]}}
    })
}

fn case_content(evil: &str) -> Value {
    json!({
        "schema": 1, "id": evil, "opened_at": 1_700_000_000_000_u64, "trigger": evil, "policy": evil,
        "table_version": 1, "stop": evil, "leading": evil, "leading_belief": 0.5,
        "hypotheses": [{"mechanism": evil, "belief": 0.5, "supporting": [evil], "contradicting": [evil], "falsifying": [evil]}],
        "evidence": [{"probe": evil, "fact": evil, "holds": true}],
        "probes": [{"probe": evil, "state": evil, "cost": evil, "elapsed_micros": 5, "output_bytes": 6, "sources": [evil]}],
        "cpu_micros": 1, "wall_micros": 2, "limitations": [evil], "omitted": [evil]
    })
}

fn deep_answer(mode: &Mode, target: &str) -> Option<String> {
    let Mode::Deep(levels) = mode else {
        return None;
    };
    if params(target).0 != "/v1/hosts/status" {
        return None;
    }
    let nested = format!("{}\"leaf\"{}", "{\"n\":".repeat(*levels), "}".repeat(*levels));
    Some(format!(
        "{{\"host_id\":\"h_1\",\"boot_id\":\"b\",\"seq\":1,\"at_ms\":1700000000000,\"status\":{{\"version\":\"plain\",\"running\":true,\"deep\":{nested}}}}}"
    ))
}

fn answer(mode: &Mode, target: &str) -> (u16, Value) {
    let (path, query) = params(target);
    let wide = match mode {
        Mode::Wide(count) => Some(*count),
        _ => None,
    };
    let evil = match mode {
        Mode::Evil(text) => text.as_str(),
        _ => "plain",
    };
    let host_ids: Vec<String> = match wide {
        Some(count) => (0..count).map(|index| format!("h_{index:06}")).collect(),
        None => vec!["h_1".to_owned(), evil.to_owned()],
    };
    match path.as_str() {
        "/v1/status" => (
            200,
            json!({"version": evil, "uptime_seconds": 5, "connected_hosts": 1, "tenant": evil}),
        ),
        "/v1/hosts" => {
            let rows: Vec<Value> = host_ids
                .iter()
                .filter(|id| query.get("host").is_none_or(|wanted| wanted == *id))
                .map(|id| host_row(id, evil))
                .collect();
            (
                200,
                json!({"hosts": rows, "next": if wide.is_some() { json!("h_next") } else { Value::Null }}),
            )
        }
        "/v1/hosts/status" => {
            let mut document = status_document(evil);
            if let Some(count) = wide {
                document["many"] = Value::Object(
                    (0..count * 4).map(|index| (format!("k{index:06}"), json!(index))).collect(),
                );
            }
            (
                200,
                json!({"host_id": "h_1", "boot_id": evil, "seq": 1, "at_ms": 1_700_000_000_000_u64, "status": document}),
            )
        }
        "/v1/incidents" => {
            let ids: Vec<String> = match wide {
                Some(count) => (0..count).map(|index| format!("i_{index:06}")).collect(),
                None => vec!["memory-1".to_owned(), evil.to_owned()],
            };
            let rows: Vec<Value> = ids
                .iter()
                .filter(|id| query.get("id").is_none_or(|wanted| wanted == *id))
                .map(|id| incident_row(query.get("host").map_or("h_1", String::as_str), id, evil))
                .collect();
            (
                200,
                json!({"incidents": rows, "next": if wide.is_some() { json!("1.61.61") } else { Value::Null }}),
            )
        }
        "/v1/cases" => {
            let mut content = case_content(evil);
            if let Some(count) = wide {
                for field in ["hypotheses", "evidence", "probes", "limitations"] {
                    let first = content[field][0].clone();
                    content[field] = Value::Array(vec![first; count]);
                }
            }
            (
                200,
                json!({"host_id": "h_1", "id": "memory-1", "content_type": evil, "content": content}),
            )
        }
        _ => (404, json!({"error": "unknown route"})),
    }
}

fn read_target(stream: &mut std::os::unix::net::UnixStream) -> String {
    let mut data = Vec::new();
    let mut byte = [0_u8; 1];
    while !data.ends_with(b"\r\n\r\n") && data.len() < 16 * 1024 {
        match stream.read(&mut byte) {
            Ok(1) => data.push(byte[0]),
            _ => break,
        }
    }
    String::from_utf8_lossy(&data).split(' ').nth(1).unwrap_or_default().to_owned()
}

fn fake_hub(mode: Mode) -> FakeHub {
    let dir = TempDir::new().unwrap();
    let socket = dir.path().join("hub.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let mode = Arc::new(Mutex::new(mode));
    let done = Arc::new(AtomicBool::new(false));
    let (shared, stop) = (Arc::clone(&mode), Arc::clone(&done));
    let worker = thread::spawn(move || {
        loop {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                    stream.set_write_timeout(Some(Duration::from_secs(3))).unwrap();
                    let target = read_target(&mut stream);
                    let current = shared.lock().unwrap().clone();
                    let (status, body) = match deep_answer(&current, &target) {
                        Some(body) => (200, body),
                        None => {
                            let (status, value) = answer(&current, &target);
                            (status, value.to_string())
                        }
                    };
                    let head = format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(body.as_bytes());
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(2));
                }
                Err(_) => break,
            }
        }
    });
    FakeHub { _dir: dir, socket, mode, done, worker: Some(worker) }
}

fn console_for(hub: &FakeHub) -> (Console, SocketAddr) {
    let client = Client::unix(&hub.socket, "acme").unwrap();
    let settings = ConsoleSettings::new(Listen::parse("127.0.0.1:0").unwrap());
    let console = Console::start(&client, &settings).unwrap();
    let address = console.local_address().unwrap();
    (console, address)
}

fn checked(address: SocketAddr, path: &str) -> Reply {
    let reply = get_tcp(address, path);
    assert_headers(&reply);
    assert_structure(&reply.body);
    assert_no_invisible(&reply.body);
    reply
}

fn pages_for(evil: &str) -> Vec<String> {
    let id = encode(evil);
    vec![
        "/".to_owned(),
        format!("/?after={id}"),
        "/hosts/h_1".to_owned(),
        format!("/hosts/{id}"),
        "/incidents".to_owned(),
        format!("/incidents?host={id}&state=open&before={id}"),
        format!("/incidents/h_1/{id}"),
        format!("/incidents/{id}/{id}"),
        "/incidents/h_1/memory-1".to_owned(),
        "/unsupported".to_owned(),
        format!("/{id}"),
    ]
}

const CORPUS: &[&str] = &[
    "<script>alert(1)</script>",
    "\"><img src=x onerror=alert(1)>",
    "' onmouseover='alert(1)",
    "javascript:alert(1)",
    "data:text/html;base64,PHNjcmlwdD5hbGVydCgxKTwvc2NyaXB0Pg==",
    "</title><script>alert(1)</script>",
    "</style><script>alert(1)</script>",
    "<!--",
    "]]>",
    "&lt;script&gt;alert(1)&lt;/script&gt;",
    "&#60;script&#62;",
    "{{7*7}}",
    "${jndi:ldap://x}",
    "\u{202e}evil.exe",
    "\u{2066}isolate\u{2069}",
    "nul\0byte",
    "esc\u{1b}[31mred",
    "line1\r\nSet-Cookie: pwned=1",
    "%3Cscript%3E",
    "tag\u{e0041}\u{e0042}chars",
    "zero\u{200b}width\u{feff}",
    "../../etc/passwd",
    "a/b?c=d#e",
    "x\" href=\"javascript:alert(1)",
];

#[test]
fn hostile_text_is_inert_on_every_page_and_in_every_position() {
    let hub = fake_hub(Mode::Evil(String::new()));
    let (_console, address) = console_for(&hub);
    for evil in CORPUS {
        *hub.mode.lock().unwrap() = Mode::Evil((*evil).to_owned());
        for path in pages_for(evil) {
            let reply = checked(address, &path);
            let visible = common::visible_part(&reply.body);
            let altered = evil.contains(['<', '>', '"', '\'', '&', '\0', '\r', '\n', '\u{1b}'])
                || evil.chars().any(|character| {
                    matches!(u32::from(character), 0x200B..=0x200F | 0x2060..=0x206F | 0xFEFF | 0xE0000..=0xE0FFF)
                });
            if altered {
                assert!(!visible.contains(evil), "{evil:?} appears verbatim in {path}");
            }
            assert!(!visible.to_ascii_lowercase().contains("<script"), "{evil:?} {path}");
            assert!(
                reply.status == 200 || reply.status == 400 || reply.status == 404,
                "{path}: {}",
                reply.status
            );
        }
        let home = checked(address, "/");
        assert!(home.status == 200 && home.has("<table"), "{evil:?}");
    }
}

#[test]
fn a_hostile_id_becomes_a_safe_link_that_leads_back_to_the_same_record() {
    let hub = fake_hub(Mode::Evil("x\" href=\"javascript:alert(1)".to_owned()));
    let (_console, address) = console_for(&hub);
    let home = checked(address, "/");
    let expected = format!("<a href=\"/hosts/{}\">", encode("x\" href=\"javascript:alert(1)"));
    assert!(home.has(&expected), "{}", home.body);
    assert!(!home.has("href=\"javascript"));
    let followed =
        checked(address, &format!("/hosts/{}", encode("x\" href=\"javascript:alert(1)")));
    assert_eq!(followed.status, 200);
}

#[test]
fn a_document_nested_beyond_the_bound_is_cut_and_one_beyond_the_parser_is_refused() {
    let hub = fake_hub(Mode::Deep(100));
    let (_console, address) = console_for(&hub);
    let reply = checked(address, "/hosts/h_1");
    assert_eq!(reply.status, 200);
    assert!(reply.has("nested too deeply to show"));
    assert!(!reply.has("leaf"));
    *hub.mode.lock().unwrap() = Mode::Deep(5000);
    let refused = checked(address, "/hosts/h_1");
    assert_eq!(refused.status, 502);
    assert!(refused.has("The Hub sent a reply the Console cannot use"));
    assert!(!refused.has("leaf"));
}

#[test]
fn a_hub_that_sends_far_more_than_a_page_cannot_make_a_page_far_larger() {
    let hub = fake_hub(Mode::Wide(5000));
    let (_console, address) = console_for(&hub);
    for (path, rows) in [("/", 200), ("/incidents", 100)] {
        let reply = checked(address, path);
        assert_eq!(reply.status, 200, "{path}");
        assert_eq!(reply.body.matches("</tr>").count(), rows + 1, "{path}");
        assert!(reply.has("only the first"), "{path}");
        assert!(reply.body.len() < 400_000, "{path}: {}", reply.body.len());
    }
    for path in ["/hosts/h_000001", "/incidents/h_000001/i_000001"] {
        let reply = checked(address, path);
        assert_eq!(reply.status, 200, "{path}");
        assert!(reply.body.len() < 1_500_000, "{path}: {}", reply.body.len());
        assert!(reply.body.matches("</tr>").count() < 1500, "{path}");
    }
}
