use std::collections::VecDeque;
use std::fmt::Write as _;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::Value;

const HEAD_LIMIT: usize = 64 * 1024;
const BODY_LIMIT: usize = 8 * 1024 * 1024;
const ANY: &str = "$any";

#[derive(Clone, Debug)]
pub struct Received {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Received {
    pub fn header(&self, name: &str) -> Option<&str> {
        let wanted = name.to_ascii_lowercase();
        self.headers.iter().find(|(key, _)| *key == wanted).map(|(_, value)| value.as_str())
    }

    pub fn json(&self) -> Option<Value> {
        serde_json::from_slice(&self.body).ok()
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Expect {
    pub method: Option<String>,
    pub path: Option<String>,
    pub json: Option<Value>,
    pub headers: Vec<(String, String)>,
    pub headers_present: Vec<String>,
    pub headers_absent: Vec<String>,
}

pub fn subset(expected: &Value, actual: &Value) -> bool {
    match (expected, actual) {
        (Value::String(text), _) if text == ANY => true,
        (Value::Object(wanted), Value::Object(found)) => wanted
            .iter()
            .all(|(key, value)| found.get(key).is_some_and(|other| subset(value, other))),
        (Value::Array(wanted), Value::Array(found)) => {
            wanted.len() == found.len()
                && wanted.iter().zip(found).all(|(left, right)| subset(left, right))
        }
        (left, right) => left == right,
    }
}

impl Expect {
    pub fn check(&self, received: &Received) -> Result<(), String> {
        if let Some(method) = &self.method
            && !method.eq_ignore_ascii_case(&received.method)
        {
            return Err(format!("expected method {method}, got {}", received.method));
        }
        if let Some(path) = &self.path
            && *path != received.path
        {
            return Err(format!("expected path {path}, got {}", received.path));
        }
        for (name, value) in &self.headers {
            match received.header(name) {
                Some(found) if found == value => {}
                Some(_) => return Err(format!("header {name} does not match")),
                None => return Err(format!("header {name} is missing")),
            }
        }
        for name in &self.headers_present {
            if received.header(name).is_none() {
                return Err(format!("header {name} is missing"));
            }
        }
        for name in &self.headers_absent {
            if received.header(name).is_some() {
                return Err(format!("header {name} must not be sent"));
            }
        }
        if let Some(wanted) = &self.json {
            let Some(found) = received.json() else {
                return Err("the body is not JSON".to_owned());
            };
            if !subset(wanted, &found) {
                return Err(format!("the body does not contain {wanted}, it is {found}"));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct Chunk {
    pub data: Vec<u8>,
    pub pause: Duration,
}

#[derive(Clone, Debug)]
pub enum Body {
    Empty,
    Bytes(Vec<u8>),
    Chunked(Vec<Chunk>),
    Stall { after: Vec<u8>, pause: Duration },
    Oversized(usize),
    Garbage(Vec<u8>),
    Hangup,
}

#[derive(Clone, Debug)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Body,
}

impl Reply {
    pub fn json(status: u16, value: &Value) -> Self {
        Self {
            status,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: Body::Bytes(value.to_string().into_bytes()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Exchange {
    pub expect: Expect,
    pub reply: Reply,
}

#[derive(Debug, Default)]
struct State {
    script: Mutex<VecDeque<Exchange>>,
    received: Mutex<Vec<Received>>,
    problems: Mutex<Vec<String>>,
}

#[derive(Debug)]
pub struct MockServer {
    address: SocketAddr,
    state: Arc<State>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl MockServer {
    pub fn start(script: Vec<Exchange>) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind a loopback port");
        listener.set_nonblocking(true).expect("make the listener non blocking");
        let address = listener.local_addr().expect("read the local address");
        let state = Arc::new(State {
            script: Mutex::new(script.into()),
            received: Mutex::new(Vec::new()),
            problems: Mutex::new(Vec::new()),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let state = Arc::clone(&state);
            let stop = Arc::clone(&stop);
            thread::spawn(move || serve(&listener, &state, &stop))
        };
        Self { address, state, stop, thread: Some(thread) }
    }

    pub fn closed() -> String {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind a loopback port");
        let address = listener.local_addr().expect("read the local address");
        drop(listener);
        format!("http://{address}")
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    pub fn received(&self) -> Vec<Received> {
        self.state.received.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn finish(mut self) -> Vec<Received> {
        self.shutdown();
        let problems = self.state.problems.lock().unwrap_or_else(PoisonError::into_inner).clone();
        assert!(problems.is_empty(), "the client sent what was not expected: {problems:?}");
        let left = self.state.script.lock().unwrap_or_else(PoisonError::into_inner).len();
        assert_eq!(left, 0, "{left} scripted exchanges were never requested");
        self.received()
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn serve(listener: &TcpListener, state: &State, stop: &AtomicBool) {
    while !stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                handle(stream, state);
            }
            Err(_) => thread::sleep(Duration::from_millis(2)),
        }
    }
}

fn handle(mut stream: TcpStream, state: &State) {
    let Some(received) = read_request(&mut stream) else {
        return;
    };
    state.received.lock().unwrap_or_else(PoisonError::into_inner).push(received.clone());
    let exchange = state.script.lock().unwrap_or_else(PoisonError::into_inner).pop_front();
    let Some(exchange) = exchange else {
        state
            .problems
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(format!("an unscripted request: {} {}", received.method, received.path));
        let _ = write_reply(&mut stream, &text_reply(418, "no exchange is scripted"));
        return;
    };
    if let Err(problem) = exchange.expect.check(&received) {
        state.problems.lock().unwrap_or_else(PoisonError::into_inner).push(problem.clone());
        let _ = write_reply(&mut stream, &text_reply(418, &problem));
        return;
    }
    let _ = write_reply(&mut stream, &exchange.reply);
}

fn text_reply(status: u16, text: &str) -> Reply {
    Reply { status, headers: Vec::new(), body: Body::Bytes(text.as_bytes().to_vec()) }
}

fn read_request(stream: &mut TcpStream) -> Option<Received> {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 4096];
    let head_end = loop {
        if let Some(position) = find(&buffer, b"\r\n\r\n") {
            break position;
        }
        if buffer.len() > HEAD_LIMIT {
            return None;
        }
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
    };
    let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut request_line = lines.next()?.split(' ');
    let method = request_line.next()?.to_owned();
    let path = request_line.next()?.to_owned();
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    let mut body = buffer[head_end + 4..].to_vec();
    let find_header =
        |name: &str| headers.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str());
    if find_header("transfer-encoding").is_some_and(|value| value.contains("chunked")) {
        body = read_chunked(stream, body)?;
    } else if let Some(length) = find_header("content-length").and_then(|v| v.parse::<usize>().ok())
    {
        if length > BODY_LIMIT {
            return None;
        }
        while body.len() < length {
            let read = stream.read(&mut chunk).ok()?;
            if read == 0 {
                return None;
            }
            body.extend_from_slice(&chunk[..read]);
        }
        body.truncate(length);
    }
    Some(Received { method, path, headers, body })
}

fn read_chunked(stream: &mut TcpStream, mut pending: Vec<u8>) -> Option<Vec<u8>> {
    let mut decoded = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        let line_end = loop {
            if let Some(position) = find(&pending, b"\r\n") {
                break position;
            }
            let read = stream.read(&mut chunk).ok()?;
            if read == 0 {
                return None;
            }
            pending.extend_from_slice(&chunk[..read]);
        };
        let size = usize::from_str_radix(
            String::from_utf8_lossy(&pending[..line_end]).split(';').next()?.trim(),
            16,
        )
        .ok()?;
        pending.drain(..line_end + 2);
        if size == 0 {
            return Some(decoded);
        }
        while pending.len() < size + 2 {
            let read = stream.read(&mut chunk).ok()?;
            if read == 0 {
                return None;
            }
            pending.extend_from_slice(&chunk[..read]);
        }
        decoded.extend_from_slice(&pending[..size]);
        pending.drain(..size + 2);
        if decoded.len() > BODY_LIMIT {
            return None;
        }
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        418 => "Unexpected Request",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        529 => "Overloaded",
        _ => "Status",
    }
}

fn write_reply(stream: &mut TcpStream, reply: &Reply) -> std::io::Result<()> {
    match &reply.body {
        Body::Hangup => return Ok(()),
        Body::Garbage(bytes) => {
            stream.write_all(bytes)?;
            return stream.flush();
        }
        _ => {}
    }
    let mut head =
        format!("HTTP/1.1 {} {}\r\nConnection: close\r\n", reply.status, reason(reply.status));
    for (name, value) in &reply.headers {
        let _ = write!(head, "{name}: {value}\r\n");
    }
    match &reply.body {
        Body::Empty => {
            head.push_str("Content-Length: 0\r\n\r\n");
            stream.write_all(head.as_bytes())?;
        }
        Body::Bytes(bytes) => {
            let _ = write!(head, "Content-Length: {}\r\n\r\n", bytes.len());
            stream.write_all(head.as_bytes())?;
            stream.write_all(bytes)?;
        }
        Body::Chunked(chunks) => {
            head.push_str("Transfer-Encoding: chunked\r\n\r\n");
            stream.write_all(head.as_bytes())?;
            for chunk in chunks {
                thread::sleep(chunk.pause);
                stream.write_all(format!("{:x}\r\n", chunk.data.len()).as_bytes())?;
                stream.write_all(&chunk.data)?;
                stream.write_all(b"\r\n")?;
                stream.flush()?;
            }
            stream.write_all(b"0\r\n\r\n")?;
        }
        Body::Stall { after, pause } => {
            head.push_str("Content-Length: 1000000\r\n\r\n");
            stream.write_all(head.as_bytes())?;
            stream.write_all(after)?;
            stream.flush()?;
            thread::sleep(*pause);
        }
        Body::Oversized(bytes) => {
            let _ = write!(head, "Content-Length: {bytes}\r\n\r\n");
            stream.write_all(head.as_bytes())?;
            let block = vec![b'a'; 8192];
            let mut left = *bytes;
            while left > 0 {
                let take = left.min(block.len());
                if stream.write_all(&block[..take]).is_err() {
                    break;
                }
                left -= take;
            }
        }
        Body::Garbage(_) | Body::Hangup => {}
    }
    stream.flush()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Expect, Received, subset};

    fn received(body: &str) -> Received {
        Received {
            method: "POST".to_owned(),
            path: "/v1/chat".to_owned(),
            headers: vec![("authorization".to_owned(), "Bearer k".to_owned())],
            body: body.as_bytes().to_vec(),
        }
    }

    #[test]
    fn a_subset_ignores_extra_keys_and_honours_the_wildcard() {
        assert!(subset(&json!({"a": 1}), &json!({"a": 1, "b": 2})));
        assert!(!subset(&json!({"a": 1}), &json!({"a": 2})));
        assert!(subset(&json!({"id": "$any"}), &json!({"id": "whatever"})));
        assert!(subset(&json!([1, {"x": "$any"}]), &json!([1, {"x": 9, "y": 0}])));
        assert!(!subset(&json!([1]), &json!([1, 2])));
    }

    #[test]
    fn an_expectation_names_what_did_not_match() {
        let expect = Expect {
            method: Some("POST".to_owned()),
            path: Some("/v1/chat".to_owned()),
            json: Some(json!({"model": "m"})),
            headers: vec![("authorization".to_owned(), "Bearer k".to_owned())],
            headers_present: vec!["authorization".to_owned()],
            headers_absent: vec!["x-api-key".to_owned()],
        };
        assert!(expect.check(&received(r#"{"model":"m","extra":1}"#)).is_ok());
        let wrong = expect.check(&received(r#"{"model":"other"}"#)).unwrap_err();
        assert!(wrong.contains("does not contain"), "{wrong}");
        let mut leaking = received(r#"{"model":"m"}"#);
        leaking.headers.push(("x-api-key".to_owned(), "k".to_owned()));
        assert!(expect.check(&leaking).unwrap_err().contains("must not be sent"));
    }
}
