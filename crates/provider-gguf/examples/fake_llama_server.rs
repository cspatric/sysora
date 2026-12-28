use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde_json::{Value, json};

const ANSWER: &str = "The disk is 91% full.";

fn log(text: &str) {
    let _ = writeln!(std::io::stderr(), "{text}");
}

type Incoming = (String, String, HashMap<String, String>, Vec<u8>);

struct Settings {
    alias: String,
    key: String,
    key_file: String,
    arguments: Vec<String>,
    directives: HashMap<String, String>,
}

fn option(arguments: &[String], name: &str) -> Option<String> {
    arguments.windows(2).find(|pair| pair[0] == name).map(|pair| pair[1].clone())
}

fn directives(model: &str) -> HashMap<String, String> {
    let bytes = std::fs::read(model).unwrap_or_default();
    let body = bytes.get(8..).unwrap_or_default();
    String::from_utf8_lossy(body)
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.trim().to_owned(), value.trim().to_owned()))
        .collect()
}

fn limit_of(name: &str) -> String {
    std::fs::read_to_string("/proc/self/limits")
        .unwrap_or_default()
        .lines()
        .find(|line| line.starts_with(name))
        .map(|line| line.split_whitespace().rev().nth(2).unwrap_or("?").to_owned())
        .unwrap_or_default()
}

fn group_matches_pid() -> bool {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let after = stat.rsplit_once(')').map_or("", |(_, rest)| rest);
    let fields: Vec<&str> = after.split_whitespace().collect();
    fields.get(2).is_some_and(|group| *group == std::process::id().to_string())
}

fn description(settings: &Settings) -> String {
    let mode = std::fs::metadata(&settings.key_file)
        .map(|metadata| metadata.permissions().mode() & 0o777)
        .unwrap_or_default();
    format!(
        "args={};env={};core={};nofile={};as={};keymode={mode:o};group={}",
        settings.arguments.join(" "),
        std::env::vars().count(),
        limit_of("Max core file size"),
        limit_of("Max open files"),
        limit_of("Max address space"),
        group_matches_pid()
    )
}

fn respond(stream: &mut TcpStream, status: u16, content_type: &str, body: &str) {
    let head = format!(
        "HTTP/1.1 {status} X\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
}

fn read_request(stream: &mut TcpStream) -> Option<Incoming> {
    let mut raw = Vec::new();
    let mut chunk = [0_u8; 4096];
    let end = loop {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            return None;
        }
        raw.extend_from_slice(&chunk[..read]);
        if let Some(position) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
            break position + 4;
        }
    };
    let head = String::from_utf8_lossy(&raw[..end]).into_owned();
    let mut lines = head.lines();
    let mut first = lines.next()?.split_whitespace();
    let (method, path) = (first.next()?.to_owned(), first.next()?.to_owned());
    let headers: HashMap<String, String> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    let length: usize =
        headers.get("content-length").and_then(|value| value.parse().ok()).unwrap_or(0);
    let mut body = raw[end..].to_vec();
    while body.len() < length {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    Some((method, path, headers, body))
}

fn chunk(settings: &Settings, delta: &Value, finish: &Value) -> String {
    let value = json!({
        "id": "chatcmpl-fake",
        "object": "chat.completion.chunk",
        "model": settings.alias,
        "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]
    });
    format!("data: {value}\n\n")
}

fn handle(stream: &mut TcpStream, settings: &Settings) {
    let Some((method, path, headers, body)) = read_request(stream) else { return };
    let expected = format!("Bearer {}", settings.key);
    if headers.get("authorization") != Some(&expected) {
        respond(stream, 401, "application/json", r#"{"error":{"message":"Invalid API Key"}}"#);
        return;
    }
    match (method.as_str(), path.as_str()) {
        ("GET", "/v1/models") => {
            let value =
                json!({"object": "list", "data": [{"id": settings.alias, "object": "model"}]});
            respond(stream, 200, "application/json", &value.to_string());
        }
        ("POST", "/v1/chat/completions") => {
            let request: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let text = if settings.directives.contains_key("echo") {
                description(settings)
            } else {
                ANSWER.to_owned()
            };
            if request["stream"] == Value::Bool(true) {
                let mut events =
                    chunk(settings, &json!({"role": "assistant", "content": ""}), &Value::Null);
                let (first, second) = text.split_at(text.len() / 2);
                events.push_str(&chunk(settings, &json!({"content": first}), &Value::Null));
                events.push_str(&chunk(settings, &json!({"content": second}), &Value::Null));
                events.push_str(&chunk(settings, &json!({}), &json!("stop")));
                let usage = json!({"id": "chatcmpl-fake", "object": "chat.completion.chunk",
                    "model": settings.alias, "choices": [],
                    "usage": {"prompt_tokens": 11, "completion_tokens": 7, "total_tokens": 18}});
                let _ = write!(events, "data: {usage}\n\ndata: [DONE]\n\n");
                respond(stream, 200, "text/event-stream", &events);
            } else {
                let value = json!({
                    "id": "chatcmpl-fake", "object": "chat.completion", "model": settings.alias,
                    "choices": [{"index": 0, "message": {"role": "assistant", "content": text},
                                 "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 11, "completion_tokens": 7, "total_tokens": 18}
                });
                respond(stream, 200, "application/json", &value.to_string());
            }
        }
        _ => respond(stream, 404, "application/json", r#"{"error":{"message":"not found"}}"#),
    }
}

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let model = option(&arguments, "--model").unwrap_or_default();
    let port: u16 = option(&arguments, "--port").and_then(|value| value.parse().ok()).unwrap_or(0);
    let key_file = option(&arguments, "--api-key-file").unwrap_or_default();
    let key = std::fs::read_to_string(&key_file).unwrap_or_default().trim().to_owned();
    let settings = Settings {
        alias: option(&arguments, "--alias").unwrap_or_default(),
        key,
        key_file,
        arguments,
        directives: directives(&model),
    };
    log(&format!("fake_llama_server pid={}", std::process::id()));
    if settings.directives.contains_key("exit_immediately") {
        log("fatal: cannot load the model");
        std::process::exit(3);
    }
    if settings.directives.contains_key("leak_key") {
        log(&format!("the api key is {}", settings.key));
        std::process::exit(4);
    }
    if settings.directives.contains_key("noise") {
        let line = "x".repeat(99);
        for _ in 0..2000 {
            log(&line);
        }
        log("END-OF-NOISE");
        std::process::exit(5);
    }
    if settings.directives.contains_key("ignore_term") {
        let flag = Arc::new(AtomicBool::new(false));
        let _ = signal_hook::flag::register(signal_hook::consts::SIGTERM, flag);
    }
    if let Some(millis) = settings.directives.get("slow_start_ms").and_then(|v| v.parse().ok()) {
        std::thread::sleep(Duration::from_millis(millis));
    }
    if let Some(marker) = settings.directives.get("bind_fail_once")
        && std::fs::OpenOptions::new().write(true).create_new(true).open(marker).is_ok()
    {
        log("fatal: cannot bind the port");
        std::process::exit(2);
    }
    let Ok(listener) = TcpListener::bind(("127.0.0.1", port)) else {
        log("fatal: cannot bind the port");
        std::process::exit(2);
    };
    let crash_after: Option<u32> =
        settings.directives.get("crash_after").and_then(|v| v.parse().ok());
    let mut served = 0_u32;
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        handle(&mut stream, &settings);
        served += 1;
        if crash_after.is_some_and(|limit| served >= limit) {
            log(&format!("fatal: simulated crash after {served} requests"));
            std::process::exit(1);
        }
    }
}
