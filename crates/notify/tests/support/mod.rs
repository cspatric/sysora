#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;
use sysora_notify::{Event, Level, Notifier, NotifySettings};
use sysora_secret::Resolver;

#[derive(Clone, Debug)]
pub struct Seen {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Seen {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

pub struct Mock {
    pub address: SocketAddr,
    seen: Arc<Mutex<Vec<Seen>>>,
    stop: Arc<AtomicBool>,
}

fn read_request(stream: &mut TcpStream) -> Option<Seen> {
    stream.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
    let mut data = Vec::new();
    let mut chunk = [0_u8; 4096];
    let head_end = loop {
        if let Some(position) = data.windows(4).position(|window| window == b"\r\n\r\n") {
            break position;
        }
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            return None;
        }
        data.extend_from_slice(&chunk[..read]);
    };
    let head = String::from_utf8_lossy(&data[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut request_line = lines.next()?.split(' ');
    let method = request_line.next()?.to_owned();
    let path = request_line.next()?.to_owned();
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(key, value)| (key.trim().to_owned(), value.trim().to_owned()))
        .collect();
    let length = headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = data[head_end + 4..].to_vec();
    while body.len() < length {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            return None;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(length);
    Some(Seen { method, path, headers, body })
}

pub fn respond(stream: &mut TcpStream, status: u16, headers: &[(&str, &str)], body: &[u8]) {
    let mut head = format!(
        "HTTP/1.1 {status} Status\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (name, value) in headers {
        let _ = write!(head, "{name}: {value}\r\n");
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

impl Mock {
    pub fn start(handler: impl Fn(usize, &Seen, &mut TcpStream) + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let handler = Arc::new(handler);
        let counter = Arc::new(AtomicUsize::new(0));
        let (seen_in, stop_in) = (Arc::clone(&seen), Arc::clone(&stop));
        thread::spawn(move || {
            for stream in listener.incoming() {
                if stop_in.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(mut stream) = stream else { continue };
                let (seen, handler) = (Arc::clone(&seen_in), Arc::clone(&handler));
                let index = counter.fetch_add(1, Ordering::SeqCst);
                thread::spawn(move || {
                    let Some(request) = read_request(&mut stream) else { return };
                    seen.lock().unwrap().push(request.clone());
                    handler(index, &request, &mut stream);
                });
            }
        });
        Self { address, seen, stop }
    }

    pub fn answering(status: u16) -> Self {
        Self::start(move |_, _, stream| respond(stream, status, &[], b"ok"))
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }

    pub fn count(&self) -> usize {
        self.seen.lock().unwrap().len()
    }

    pub fn requests(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    pub fn wait_for(&self, count: usize) -> bool {
        wait_until(Duration::from_secs(10), || self.count() >= count)
    }
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.address);
    }
}

pub fn wait_until(limit: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if condition() {
            return true;
        }
        thread::sleep(Duration::from_millis(5));
    }
    condition()
}

#[derive(Clone, Default)]
pub struct Environment(Arc<Mutex<HashMap<String, String>>>);

impl Environment {
    pub fn with(pairs: &[(&str, &str)]) -> Self {
        let environment = Self::default();
        for (name, value) in pairs {
            environment.set(name, value);
        }
        environment
    }

    pub fn set(&self, name: &str, value: &str) {
        self.0.lock().unwrap().insert(name.to_owned(), value.to_owned());
    }

    pub fn remove(&self, name: &str) {
        self.0.lock().unwrap().remove(name);
    }

    pub fn resolver(&self) -> Resolver {
        let table = Arc::clone(&self.0);
        Resolver::new(move |name| table.lock().unwrap().get(name).map(OsString::from), 0)
    }
}

pub fn settings(text: &str) -> NotifySettings {
    let table: toml::Table = toml::from_str(text).unwrap();
    NotifySettings::from_table(&table).unwrap()
}

pub fn channel(name: &str, kind: &str, url: &str, extra: &str) -> String {
    let backoff = if extra.contains("retry_backoff") { "" } else { "retry_backoff = \"10ms\"\n" };
    format!(
        "[[channels]]\nname = \"{name}\"\nkind = \"{kind}\"\nurl = \"{url}\"\nallow = [\"hooks.example.com\"]\n{backoff}{extra}\n"
    )
}

pub fn hidden(name: &str, kind: &str, extra: &str) -> String {
    format!(
        "[[channels]]\nname = \"{name}\"\nkind = \"{kind}\"\nallow = [\"hooks.example.com\"]\nretry_backoff = \"10ms\"\n{extra}\n"
    )
}

pub fn notifier(text: &str, environment: &Environment) -> Notifier {
    Notifier::start(&settings(text), environment.resolver()).unwrap()
}

pub fn event(incident: &str, level: Level, resolved: bool, updated_ms: u64) -> Event {
    Event {
        tenant: "acme".to_owned(),
        host_id: "h_1".to_owned(),
        host_name: "web-1".to_owned(),
        incident_id: incident.to_owned(),
        domain: "cpu".to_owned(),
        level,
        resolved,
        opened_ms: 1_000,
        updated_ms,
        resolved_ms: resolved.then_some(updated_ms),
        summary: "cpu saturated on web-1".to_owned(),
    }
}

pub fn stats(notifier: &Notifier, channel: &str) -> sysora_notify::ChannelStats {
    notifier.stats().into_iter().find(|stats| stats.name == channel).unwrap()
}

pub fn settled(
    notifier: &Notifier,
    channel: &str,
    done: impl Fn(&sysora_notify::Counters) -> bool,
) -> bool {
    wait_until(Duration::from_secs(15), || done(&stats(notifier, channel).counters))
}
