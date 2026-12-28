#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::time::{Duration, Instant};

use common::{assert_headers, assert_structure, get_tcp, get_unix, parse_reply, send_tcp};
use sha2::{Digest, Sha256};
use sysora_console::{Console, ConsoleSettings, Limits, Listen};
use sysora_sdk::Client;
use tempfile::TempDir;

fn dead_client() -> Client {
    Client::unix("/nonexistent/hub.sock", "acme").unwrap()
}

fn start(limits: Limits) -> Console {
    let settings = ConsoleSettings { listen: Listen::parse("127.0.0.1:0").unwrap(), limits };
    Console::start(&dead_client(), &settings).unwrap()
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let group = chunk
            .iter()
            .enumerate()
            .fold(0_u32, |acc, (index, byte)| acc | (u32::from(*byte) << (16 - 8 * index)));
        for position in 0..4 {
            if position <= chunk.len() {
                out.push(char::from(ALPHABET[((group >> (18 - 6 * position)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[test]
fn every_route_and_every_refusal_carries_the_policy_headers_and_only_known_markup() {
    let console = start(Limits::default());
    let address = console.local_address().unwrap();
    let long = format!("/{}", "a".repeat(3000));
    let paths = [
        "/",
        "/hosts/h_1",
        "/incidents",
        "/incidents?state=open&host=h_1",
        "/incidents/h_1/memory-1",
        "/unsupported",
        "/nope",
        "/hosts/%00",
        "/incidents?state=closed",
        "/favicon.ico",
        long.as_str(),
    ];
    let mut statuses = Vec::new();
    for path in paths {
        let reply = get_tcp(address, path);
        assert_headers(&reply);
        assert_eq!(reply.header("content-type"), Some("text/html; charset=utf-8"), "{path}");
        assert_structure(&reply.body);
        statuses.push(reply.status);
    }
    assert_eq!(statuses, [502, 502, 502, 502, 502, 200, 404, 400, 400, 404, 414]);
    let health = get_tcp(address, "/healthz");
    assert_eq!((health.status, health.body.as_str()), (200, "ok\n"));
    assert_headers(&health);
}

#[test]
fn an_unreachable_hub_is_said_plainly_and_nothing_stale_is_shown() {
    let console = start(Limits::default());
    let reply = get_tcp(console.local_address().unwrap(), "/");
    assert_eq!(reply.status, 502);
    assert!(reply.has("The Hub cannot be reached"));
    assert!(reply.has("Nothing is shown rather than old data"));
    assert!(reply.has("Tenant <code>acme</code>"));
    assert!(!reply.has("<table"));
}

#[test]
fn the_stylesheet_is_the_only_style_and_its_hash_is_the_one_in_the_policy() {
    let console = start(Limits::default());
    let reply = get_tcp(console.local_address().unwrap(), "/unsupported");
    let style = reply.body.split("<style>").nth(1).unwrap().split("</style>").next().unwrap();
    assert_eq!(reply.body.matches("<style>").count(), 1);
    for forbidden in
        ["<script", "<link", "<img", "<iframe", "<form", "<input", "<object", "<embed", " style="]
    {
        assert!(!reply.body.contains(forbidden), "{forbidden}");
    }
    assert!(style.len() <= 3072, "{} bytes", style.len());
    let hash = base64(&Sha256::digest(style.as_bytes()));
    let policy = reply.header("content-security-policy").unwrap();
    assert!(policy.contains(&format!("style-src 'sha256-{hash}'")), "{policy}");
}

#[test]
fn only_get_is_answered_and_a_request_with_a_body_is_refused() {
    let console = start(Limits::default());
    let address = console.local_address().unwrap();
    let host = format!("Host: {address}\r\n");
    for method in ["POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS", "TRACE", "CONNECT", "FROB"]
    {
        let raw = format!("{method} / HTTP/1.1\r\n{host}\r\n");
        let reply = send_tcp(address, raw.as_bytes());
        assert_eq!(reply.status, 405, "{method}");
        assert_eq!(reply.header("allow"), Some("GET"));
        assert_headers(&reply);
    }
    for (name, raw) in [
        ("body", format!("GET / HTTP/1.1\r\n{host}Content-Length: 5\r\n\r\nhello")),
        ("chunked", format!("GET / HTTP/1.1\r\n{host}Transfer-Encoding: chunked\r\n\r\n0\r\n\r\n")),
        ("absolute", format!("GET http://{address}/ HTTP/1.1\r\n{host}\r\n")),
        ("no host", "GET / HTTP/1.1\r\n\r\n".to_owned()),
        ("two hosts", format!("GET / HTTP/1.1\r\n{host}{host}\r\n")),
        ("folded", format!("GET / HTTP/1.1\r\n{host}X: a\r\n b: c\r\n\r\n")),
        ("garbage", "\x16\x03\x01\x02\x00\x01\x00\x01\x03\x03\r\n\r\n".to_owned()),
    ] {
        let reply = send_tcp(address, raw.as_bytes());
        assert_eq!(reply.status, 400, "{name}");
        assert_headers(&reply);
    }
    assert_eq!(send_tcp(address, format!("GET / HTTP/2\r\n{host}\r\n").as_bytes()).status, 505);
}

#[test]
fn a_host_name_that_is_not_the_consoles_own_is_refused_against_rebinding() {
    let console = start(Limits::default());
    let address = console.local_address().unwrap();
    let port = address.port();
    for name in ["evil.example", "127.0.0.1.evil.example", "192.0.2.7", "0.0.0.0"] {
        let raw = format!("GET /unsupported HTTP/1.1\r\nHost: {name}:{port}\r\n\r\n");
        let reply = send_tcp(address, raw.as_bytes());
        assert_eq!(reply.status, 421, "{name}");
        assert_headers(&reply);
        assert!(!reply.has(name));
    }
    let wrong_port =
        format!("GET /unsupported HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n", port.wrapping_add(1));
    assert_eq!(send_tcp(address, wrong_port.as_bytes()).status, 421);
    let no_port = "GET /unsupported HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n";
    assert_eq!(send_tcp(address, no_port.as_bytes()).status, 421);
    for name in ["127.0.0.1", "localhost", "LOCALHOST"] {
        let raw = format!("GET /unsupported HTTP/1.1\r\nHost: {name}:{port}\r\n\r\n");
        assert_eq!(send_tcp(address, raw.as_bytes()).status, 200, "{name}");
    }
}

#[test]
fn a_head_over_the_limit_is_refused_and_so_is_a_target_over_its_own() {
    let console = start(Limits::default());
    let address = console.local_address().unwrap();
    let host = format!("Host: {address}\r\n");
    let big = format!("GET / HTTP/1.1\r\n{host}X-Padding: {}\r\n\r\n", "a".repeat(9000));
    let reply = send_tcp(address, big.as_bytes());
    assert_eq!(reply.status, 431);
    assert_headers(&reply);
    let endless = TcpStream::connect(address).unwrap();
    endless.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut endless = endless;
    let _ = endless.write_all(format!("GET / HTTP/1.1\r\n{host}X: ").as_bytes());
    let block = vec![b'a'; 4096];
    for _ in 0..16 {
        if endless.write_all(&block).is_err() {
            break;
        }
    }
    let mut raw = Vec::new();
    let _ = endless.read_to_end(&mut raw);
    assert_eq!(parse_reply(&raw).status, 431);
    let many = format!("GET / HTTP/1.1\r\n{host}{}\r\n", "X-A: b\r\n".repeat(70));
    assert_eq!(send_tcp(address, many.as_bytes()).status, 400);
}

#[test]
fn a_client_that_is_too_slow_is_cut_at_the_deadline() {
    let limits = Limits { request_timeout: Duration::from_millis(400), ..Limits::default() };
    let console = start(limits);
    let address = console.local_address().unwrap();
    let started = Instant::now();
    let mut stream = TcpStream::connect(address).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    stream.write_all(b"GET / HT").unwrap();
    let mut raw = Vec::new();
    let _ = stream.read_to_end(&mut raw);
    assert_eq!(parse_reply(&raw).status, 408);
    assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
    let started = Instant::now();
    let mut stream = TcpStream::connect(address).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    for byte in b"GET / HTTP/1.1\r\nHost: x\r\n" {
        if stream.write_all(&[*byte]).is_err() {
            break;
        }
        std::thread::sleep(Duration::from_millis(60));
    }
    let mut raw = Vec::new();
    let _ = stream.read_to_end(&mut raw);
    assert!(raw.is_empty() || parse_reply(&raw).status == 408);
    assert!(started.elapsed() < Duration::from_secs(4), "{:?}", started.elapsed());
}

fn wait_closed(stream: &mut TcpStream) -> Vec<u8> {
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut raw = Vec::new();
    let _ = stream.read_to_end(&mut raw);
    raw
}

#[test]
fn connections_over_the_total_or_the_per_address_cap_are_refused_at_once() {
    for (total, per_address) in [(3, 3), (4, 2)] {
        let limits = Limits {
            max_connections: total,
            max_per_address: per_address,
            request_timeout: Duration::from_secs(20),
            ..Limits::default()
        };
        let console = start(limits);
        let address = console.local_address().unwrap();
        let mut stalled: Vec<TcpStream> =
            (0..per_address).map(|_| TcpStream::connect(address).unwrap()).collect();
        std::thread::sleep(Duration::from_millis(200));
        let started = Instant::now();
        let mut refused = TcpStream::connect(address).unwrap();
        let raw = wait_closed(&mut refused);
        assert_eq!(parse_reply(&raw).status, 503, "{total}/{per_address}");
        assert!(started.elapsed() < Duration::from_secs(2));
        stalled.clear();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(get_tcp(address, "/healthz").status, 200);
    }
}

#[test]
fn a_non_loopback_address_is_refused_even_when_the_settings_are_built_by_hand() {
    for text in ["0.0.0.0:0", "[::]:0", "192.0.2.1:0", "198.51.100.9:8080"] {
        let address: std::net::SocketAddr = text.parse().unwrap();
        let settings = ConsoleSettings::new(Listen::Loopback(address));
        let error = Console::start(&dead_client(), &settings).unwrap_err().to_string();
        assert!(error.contains("no client authentication"), "{text}: {error}");
    }
    let relative = ConsoleSettings::new(Listen::Unix("relative.sock".into()));
    assert!(Console::start(&dead_client(), &relative).is_err());
    let limits = Limits { max_connections: 0, ..Limits::default() };
    let settings =
        ConsoleSettings { limits, ..ConsoleSettings::new(Listen::parse("127.0.0.1:0").unwrap()) };
    assert!(Console::start(&dead_client(), &settings).is_err());
}

#[test]
fn the_unix_socket_is_private_and_a_live_or_foreign_path_is_never_taken_over() {
    let root = TempDir::new().unwrap();
    let socket = root.path().join("run").join("console.sock");
    let settings = ConsoleSettings::new(Listen::Unix(socket.clone()));
    let mut console = Console::start(&dead_client(), &settings).unwrap();
    assert_eq!(console.socket_path(), Some(socket.as_path()));
    let mode = |path: &std::path::Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&socket), 0o600);
    assert_eq!(mode(socket.parent().unwrap()), 0o700);
    let health = get_unix(&socket, "/healthz");
    assert_eq!((health.status, health.body.as_str()), (200, "ok\n"));
    assert_headers(&health);
    let page = get_unix(&socket, "/unsupported");
    assert_eq!(page.status, 200);
    assert_structure(&page.body);
    let second = Console::start(&dead_client(), &settings).unwrap_err().to_string();
    assert!(second.contains("already listening"), "{second}");
    console.stop();
    assert!(!socket.exists());

    let stale = root.path().join("run").join("stale.sock");
    drop(UnixListener::bind(&stale).unwrap());
    assert!(stale.exists());
    let mut revived =
        Console::start(&dead_client(), &ConsoleSettings::new(Listen::Unix(stale.clone()))).unwrap();
    assert_eq!(get_unix(&stale, "/healthz").status, 200);
    revived.stop();

    let plain = root.path().join("run").join("plain");
    fs::write(&plain, b"not a socket").unwrap();
    let refused =
        Console::start(&dead_client(), &ConsoleSettings::new(Listen::Unix(plain.clone())));
    assert!(refused.unwrap_err().to_string().contains("not a socket"));
    assert_eq!(fs::read(&plain).unwrap(), b"not a socket");

    let open = root.path().join("open");
    fs::create_dir(&open).unwrap();
    fs::set_permissions(&open, fs::Permissions::from_mode(0o755)).unwrap();
    let wide = ConsoleSettings::new(Listen::Unix(open.join("console.sock")));
    let error = Console::start(&dead_client(), &wide).unwrap_err().to_string();
    assert!(error.contains("mode 0700"), "{error}");
}

#[test]
fn stopping_the_console_closes_the_listener() {
    let mut console = start(Limits::default());
    let address = console.local_address().unwrap();
    assert_eq!(get_tcp(address, "/healthz").status, 200);
    console.stop();
    assert!(TcpStream::connect_timeout(&address, Duration::from_millis(500)).is_err());
}
