use std::io::{BufRead, BufReader, Read, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::config::split_http_url;
use crate::error::McpError;
use crate::http::{HttpLimits, post, sse_messages};
use crate::limits::McpLimits;
use crate::rpc::{self, Incoming, classify, parse_bounded};
use crate::secret::Secret;

const MAX_SKIPPED: usize = 1000;

pub trait Transport: Send {
    fn notify(&mut self, message: &Value) -> Result<(), McpError>;
    fn call(&mut self, message: &Value, id: u64) -> Result<Value, McpError>;
    fn diagnostics(&self) -> String {
        String::new()
    }
    fn close(&mut self);
}

pub struct ChildIo {
    pub stdin: Box<dyn Write + Send>,
    pub stdout: Box<dyn Read + Send>,
    pub stderr: Box<dyn Read + Send>,
    pub guard: Box<dyn Send>,
}

type Frame = Result<Vec<u8>, McpError>;

fn read_frames(stream: Box<dyn Read + Send>, limit: usize, sender: &mpsc::Sender<Frame>) {
    let mut reader = BufReader::new(stream);
    loop {
        let mut line = Vec::new();
        let read = reader.by_ref().take(limit as u64 + 2).read_until(b'\n', &mut line);
        match read {
            Ok(0) | Err(_) => {
                let _ = sender.send(Err(McpError::Closed));
                return;
            }
            Ok(_) => {}
        }
        if line.len() > limit + 1 || (line.len() == limit + 1 && !line.ends_with(b"\n")) {
            let _ = sender.send(Err(McpError::MessageTooLarge { size: line.len(), limit }));
            return;
        }
        while line.last().is_some_and(|byte| *byte == b'\n' || *byte == b'\r') {
            line.pop();
        }
        if !line.is_empty() && sender.send(Ok(line)).is_err() {
            return;
        }
    }
}

pub struct StdioTransport {
    stdin: Box<dyn Write + Send>,
    frames: Receiver<Frame>,
    stderr: Arc<Mutex<Vec<u8>>>,
    limits: McpLimits,
    _guard: Box<dyn Send>,
    poisoned: bool,
}

impl StdioTransport {
    pub fn new(io: ChildIo, limits: &McpLimits) -> Self {
        let (sender, frames) = mpsc::channel();
        let max = limits.max_message_bytes;
        let stdout = io.stdout;
        thread::spawn(move || read_frames(stdout, max, &sender));
        let stderr = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&stderr);
        let cap = limits.max_stderr_bytes;
        let mut source = io.stderr;
        thread::spawn(move || {
            let mut buffer = [0_u8; 4096];
            while let Ok(count) = source.read(&mut buffer) {
                if count == 0 {
                    break;
                }
                if let Ok(mut guard) = sink.lock() {
                    let room = cap.saturating_sub(guard.len()).min(count);
                    guard.extend_from_slice(&buffer[..room]);
                }
            }
        });
        Self {
            stdin: io.stdin,
            frames,
            stderr,
            limits: limits.clone(),
            _guard: io.guard,
            poisoned: false,
        }
    }

    fn write_line(&mut self, message: &Value) -> Result<(), McpError> {
        let mut text = message.to_string();
        text.push('\n');
        self.stdin
            .write_all(text.as_bytes())
            .and_then(|()| self.stdin.flush())
            .map_err(|error| McpError::Transport(format!("cannot write to the server: {error}")))
    }
}

impl Transport for StdioTransport {
    fn notify(&mut self, message: &Value) -> Result<(), McpError> {
        if self.poisoned {
            return Err(McpError::Closed);
        }
        self.write_line(message)
    }

    fn call(&mut self, message: &Value, id: u64) -> Result<Value, McpError> {
        if self.poisoned {
            return Err(McpError::Closed);
        }
        self.write_line(message)?;
        let timeout = Duration::from_secs(self.limits.request_timeout_secs);
        let deadline = Instant::now() + timeout;
        let mut skipped = 0;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let frame = match self.frames.recv_timeout(remaining) {
                Ok(frame) => frame,
                Err(RecvTimeoutError::Timeout) => {
                    self.poisoned = true;
                    return Err(McpError::Timeout(timeout.as_secs()));
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.poisoned = true;
                    return Err(McpError::Closed);
                }
            };
            let bytes = frame.inspect_err(|_| self.poisoned = true)?;
            let value = parse_bounded(&bytes, self.limits.max_message_bytes)
                .inspect_err(|_| self.poisoned = true)?;
            match classify(&value).inspect_err(|_| self.poisoned = true)? {
                Incoming::Response { id: found, .. } | Incoming::Error { id: found, .. }
                    if found == id =>
                {
                    return Ok(value);
                }
                Incoming::Request { id: other, .. } => {
                    let reply = rpc::failure(
                        &other,
                        rpc::METHOD_NOT_FOUND,
                        "this client does not serve requests",
                    );
                    self.write_line(&reply)?;
                }
                _ => {}
            }
            skipped += 1;
            if skipped > MAX_SKIPPED {
                self.poisoned = true;
                return Err(McpError::Malformed("too many unrelated messages".to_owned()));
            }
        }
    }

    fn diagnostics(&self) -> String {
        self.stderr
            .lock()
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default()
    }

    fn close(&mut self) {
        self.poisoned = true;
    }
}

pub struct HttpTransport {
    host: String,
    port: u16,
    path: String,
    bearer: Option<Secret>,
    session: Option<String>,
    limits: McpLimits,
}

impl HttpTransport {
    pub fn new(url: &str, bearer: Option<Secret>, limits: &McpLimits) -> Result<Self, McpError> {
        let (host, port, path) = split_http_url(url)?;
        Ok(Self { host, port, path, bearer, session: None, limits: limits.clone() })
    }

    fn headers(&self) -> Vec<(String, String)> {
        let mut headers =
            vec![("MCP-Protocol-Version".to_owned(), rpc::PROTOCOL_VERSION.to_owned())];
        if let Some(secret) = &self.bearer {
            headers.push(("Authorization".to_owned(), format!("Bearer {}", secret.expose())));
        }
        if let Some(session) = &self.session {
            headers.push(("Mcp-Session-Id".to_owned(), session.clone()));
        }
        headers
    }

    fn send(&mut self, message: &Value) -> Result<crate::http::HttpResponse, McpError> {
        let limits = HttpLimits {
            max_body_bytes: self.limits.max_message_bytes,
            timeout: Duration::from_secs(self.limits.request_timeout_secs),
        };
        let body = message.to_string();
        let response =
            post(&self.host, self.port, &self.path, &self.headers(), body.as_bytes(), &limits)?;
        if let Some(session) = response.headers.get("mcp-session-id")
            && session.len() <= 256
            && session.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
        {
            self.session = Some(session.clone());
        }
        match response.status {
            200 | 202 => Ok(response),
            401 | 403 => Err(McpError::Refused(format!(
                "the server refused the credentials with status {}",
                response.status
            ))),
            status => Err(McpError::Transport(format!("the server answered with status {status}"))),
        }
    }
}

impl Transport for HttpTransport {
    fn notify(&mut self, message: &Value) -> Result<(), McpError> {
        self.send(message).map(|_| ())
    }

    fn call(&mut self, message: &Value, id: u64) -> Result<Value, McpError> {
        let response = self.send(message)?;
        let content_type =
            response.headers.get("content-type").cloned().unwrap_or_default().to_ascii_lowercase();
        let candidates: Vec<Vec<u8>> = if content_type.starts_with("text/event-stream") {
            sse_messages(&response.body)
        } else if content_type.starts_with("application/json") {
            vec![response.body]
        } else {
            return Err(McpError::Malformed(format!("unexpected content type {content_type:?}")));
        };
        for bytes in candidates.into_iter().take(MAX_SKIPPED) {
            let value = parse_bounded(&bytes, self.limits.max_message_bytes)?;
            if let Ok(Incoming::Response { id: found, .. } | Incoming::Error { id: found, .. }) =
                classify(&value)
                && found == id
            {
                return Ok(value);
            }
        }
        Err(McpError::Malformed("the response did not contain an answer to the request".to_owned()))
    }

    fn close(&mut self) {}
}

opaque_debug!(ChildIo, StdioTransport, HttpTransport);
