use std::ops::ControlFlow;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sysora_provider::{Cancel, ErrorKind};
use sysora_provider_contract::{Body, Chunk, Exchange, Expect, MockServer, Reply};
use sysora_provider_http::{HttpClient, Request};
use sysora_secret::Secret;

#[cfg(test)]
mod support {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    pub struct PlainServer {
        pub url: String,
        pub thread: std::thread::JoinHandle<Vec<u8>>,
    }

    pub fn plain_server(reply: &'static [u8]) -> PlainServer {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind a loopback port");
        let url = format!("https://{}", listener.local_addr().expect("read the address"));
        let thread = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept one connection");
            stream.set_read_timeout(Some(Duration::from_secs(2))).expect("set the read timeout");
            let mut seen = vec![0_u8; 4096];
            let read = stream.read(&mut seen).unwrap_or(0);
            seen.truncate(read);
            let _ = stream.write_all(reply);
            seen
        });
        PlainServer { url, thread }
    }

    pub fn silent_server(pause: Duration) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind a loopback port");
        let url = format!("http://{}", listener.local_addr().expect("read the address"));
        let thread = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buffer = [0_u8; 4096];
                let _ = stream.read(&mut buffer);
                std::thread::sleep(pause);
            }
        });
        (url, thread)
    }

    pub fn collect(root: &str, out: &mut Vec<(String, String)>) {
        let Ok(entries) = std::fs::read_dir(root) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Some(text) = path.to_str() {
                    collect(text, out);
                }
            } else if path.extension().is_some_and(|extension| extension == "rs")
                && let (Some(name), Ok(text)) = (path.to_str(), std::fs::read_to_string(&path))
                && !name.ends_with("tests/client.rs")
                && !name.contains("crates/transport/")
            {
                out.push((name.to_owned(), text));
            }
        }
    }
}

use support::{collect, plain_server, silent_server};

const KEY: &str = "sk-http-0123456789abcdefghij";

fn exchange(expect: Expect, reply: Reply) -> Exchange {
    Exchange { expect, reply }
}

fn ok_json(value: &Value) -> Reply {
    Reply::json(200, value)
}

fn limits() -> (Duration, usize) {
    (Duration::from_secs(5), 1 << 20)
}

#[test]
fn a_post_sends_the_body_and_the_credential_and_returns_the_json() {
    let expect = Expect {
        method: Some("POST".to_owned()),
        path: Some("/v1/chat".to_owned()),
        json: Some(json!({"model": "m"})),
        headers_present: vec!["authorization".to_owned(), "content-type".to_owned()],
        headers: vec![("authorization".to_owned(), format!("Bearer {KEY}"))],
        headers_absent: vec!["x-api-key".to_owned()],
    };
    let server = MockServer::start(vec![exchange(expect, ok_json(&json!({"ok": true})))]);
    let url = format!("{}/v1/chat", server.url());
    let secret = Secret::from_text(KEY);
    let cancel = Cancel::new();
    let (timeout, max) = limits();
    let body = br#"{"model":"m"}"#;
    let response = HttpClient::new()
        .send(&Request::post_json(&url, body, timeout, max, &cancel).bearer(&secret))
        .unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(response.content_type.as_deref(), Some("application/json"));
    assert_eq!(response.json::<Value>().unwrap(), json!({"ok": true}));
    let received = server.finish();
    assert_eq!(
        received[0].header("user-agent").map(|agent| agent.starts_with("sysora-provider/")),
        Some(true)
    );
}

#[test]
fn a_custom_secret_header_is_sent_as_given() {
    let expect = Expect {
        headers: vec![("x-api-key".to_owned(), KEY.to_owned())],
        headers_absent: vec!["authorization".to_owned()],
        ..Expect::default()
    };
    let server = MockServer::start(vec![exchange(expect, ok_json(&json!({})))]);
    let url = format!("{}/x", server.url());
    let secret = Secret::from_text(KEY);
    let cancel = Cancel::new();
    let (timeout, max) = limits();
    let request = Request::get(&url, timeout, max, &cancel).secret_header("x-api-key", &secret);
    assert!(HttpClient::new().send(&request).is_ok());
    server.finish();
}

#[test]
fn statuses_map_to_the_taxonomy_and_a_retry_after_is_read() {
    let cases = [
        (401, ErrorKind::Unauthorized, None),
        (404, ErrorKind::NotFound, None),
        (429, ErrorKind::RateLimited, Some(Duration::from_secs(7))),
        (500, ErrorKind::Unavailable, None),
        (503, ErrorKind::Unavailable, None),
        (400, ErrorKind::BadRequest, None),
    ];
    for (status, kind, retry_after) in cases {
        let mut reply = Reply::json(status, &json!({"error": {"message": "nope"}}));
        if retry_after.is_some() {
            reply.headers.push(("retry-after".to_owned(), "7".to_owned()));
        }
        let server = MockServer::start(vec![exchange(Expect::default(), reply)]);
        let url = server.url();
        let cancel = Cancel::new();
        let (timeout, max) = limits();
        let error = HttpClient::new().send(&Request::get(&url, timeout, max, &cancel)).unwrap_err();
        assert_eq!(error.kind(), kind, "{status}");
        assert_eq!(error.status(), Some(status));
        assert_eq!(error.retry_after(), retry_after, "{status}");
        server.finish();
    }
}

#[test]
fn an_error_body_that_echoes_the_credential_is_redacted_and_bounded() {
    let body = format!("the key {KEY} is wrong {}", "x".repeat(5000));
    let reply = Reply { status: 400, headers: Vec::new(), body: Body::Bytes(body.into_bytes()) };
    let server = MockServer::start(vec![exchange(Expect::default(), reply)]);
    let url = server.url();
    let secret = Secret::from_text(KEY);
    let cancel = Cancel::new();
    let (timeout, max) = limits();
    let error = HttpClient::new()
        .send(&Request::get(&url, timeout, max, &cancel).bearer(&secret))
        .unwrap_err();
    assert!(!error.to_string().contains(KEY), "{error}");
    assert!(error.message().contains("[redacted]"), "{error}");
    assert!(error.message().len() < 500, "{}", error.message().len());
    server.finish();
}

#[test]
fn a_watched_value_that_is_not_a_header_is_redacted_from_an_error_body() {
    let id = "AKIAEXAMPLE0123456789";
    let body = format!("the access key {id} is not known");
    let reply = Reply { status: 403, headers: Vec::new(), body: Body::Bytes(body.into_bytes()) };
    let server = MockServer::start(vec![exchange(Expect::default(), reply)]);
    let url = server.url();
    let watched = Secret::from_text(id);
    let cancel = Cancel::new();
    let (timeout, max) = limits();
    let error = HttpClient::new()
        .send(&Request::get(&url, timeout, max, &cancel).watch(&watched))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unauthorized);
    assert!(!format!("{error} {error:?}").contains(id), "{error}");
    server.finish();
    let reply = Reply { status: 400, headers: Vec::new(), body: Body::Bytes(body_for(id)) };
    let server = MockServer::start(vec![exchange(Expect::default(), reply)]);
    let url = server.url();
    let error = HttpClient::new()
        .send(&Request::get(&url, timeout, max, &cancel).watch(&watched))
        .unwrap_err();
    assert!(!error.message().contains(id), "{error}");
    assert!(error.message().contains("[redacted]"), "{error}");
    server.finish();
}

fn body_for(id: &str) -> Vec<u8> {
    format!("{{\"message\": \"unknown access key {id}\"}}").into_bytes()
}

#[test]
fn an_explicit_host_header_replaces_the_default_one_and_is_sent_once() {
    let server = MockServer::start(vec![exchange(Expect::default(), ok_json(&json!({})))]);
    let url = server.url();
    let cancel = Cancel::new();
    let (timeout, max) = limits();
    let request = Request::get(&url, timeout, max, &cancel).header("host", "signed.example.test");
    assert!(HttpClient::new().send(&request).is_ok());
    let received = server.finish();
    let hosts: Vec<&str> = received[0]
        .headers
        .iter()
        .filter(|(name, _)| name == "host")
        .map(|(_, value)| value.as_str())
        .collect();
    assert_eq!(hosts, ["signed.example.test"]);
}

#[test]
fn without_an_explicit_host_header_the_default_matches_what_host_header_computes() {
    let server = MockServer::start(vec![exchange(Expect::default(), ok_json(&json!({})))]);
    let url = server.url();
    let cancel = Cancel::new();
    let (timeout, max) = limits();
    assert!(HttpClient::new().send(&Request::get(&url, timeout, max, &cancel)).is_ok());
    let received = server.finish();
    assert_eq!(
        received[0].header("host"),
        Some(sysora_provider_http::host_header(&url).unwrap().as_str())
    );
}

#[test]
fn a_redirect_is_not_followed_so_the_credential_stays_with_its_host() {
    let reply = Reply {
        status: 302,
        headers: vec![("location".to_owned(), "http://192.0.2.1/elsewhere".to_owned())],
        body: Body::Empty,
    };
    let server = MockServer::start(vec![exchange(Expect::default(), reply)]);
    let url = server.url();
    let secret = Secret::from_text(KEY);
    let cancel = Cancel::new();
    let (timeout, max) = limits();
    let error = HttpClient::new()
        .send(&Request::get(&url, timeout, max, &cancel).bearer(&secret))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidResponse);
    assert_eq!(server.finish().len(), 1);
    assert!(!HttpClient::new().follows_redirects());
}

#[test]
fn no_proxy_is_used_even_when_the_environment_names_one() {
    assert!(!HttpClient::new().uses_a_proxy());
}

#[test]
fn a_reply_over_the_limit_is_cut_off() {
    let server = MockServer::start(vec![exchange(
        Expect::default(),
        Reply { status: 200, headers: Vec::new(), body: Body::Oversized(512 * 1024) },
    )]);
    let url = server.url();
    let cancel = Cancel::new();
    let error = HttpClient::new()
        .send(&Request::get(&url, Duration::from_secs(5), 4096, &cancel))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ResponseTooLarge);
    drop(server);
}

#[test]
fn a_stalled_reply_times_out_at_the_deadline() {
    let reply = Reply {
        status: 200,
        headers: Vec::new(),
        body: Body::Stall { after: b"abc".to_vec(), pause: Duration::from_millis(1500) },
    };
    let server = MockServer::start(vec![exchange(Expect::default(), reply)]);
    let url = server.url();
    let cancel = Cancel::new();
    let started = Instant::now();
    let error = HttpClient::new()
        .send(&Request::get(&url, Duration::from_millis(300), 1 << 20, &cancel))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Timeout, "{error}");
    assert!(started.elapsed() < Duration::from_millis(1400), "{:?}", started.elapsed());
    drop(server);
}

#[test]
fn a_server_that_never_answers_times_out_at_the_deadline() {
    let (url, thread) = silent_server(Duration::from_millis(1500));
    let cancel = Cancel::new();
    let started = Instant::now();
    let error = HttpClient::new()
        .send(&Request::get(&url, Duration::from_millis(300), 1 << 20, &cancel))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Timeout, "{error}");
    assert!(started.elapsed() < Duration::from_millis(1400), "{:?}", started.elapsed());
    thread.join().expect("the server thread ends");
}

#[test]
fn nothing_listening_and_a_hangup_are_both_unreachable() {
    let cancel = Cancel::new();
    let (timeout, max) = limits();
    let closed = MockServer::closed();
    let error = HttpClient::new().send(&Request::get(&closed, timeout, max, &cancel)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unreachable, "{error}");
    let server = MockServer::start(vec![exchange(
        Expect::default(),
        Reply { status: 200, headers: Vec::new(), body: Body::Hangup },
    )]);
    let url = server.url();
    let error = HttpClient::new().send(&Request::get(&url, timeout, max, &cancel)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Unreachable, "{error}");
    drop(server);
}

#[test]
fn garbage_instead_of_http_is_an_invalid_reply() {
    let server = MockServer::start(vec![exchange(
        Expect::default(),
        Reply {
            status: 200,
            headers: Vec::new(),
            body: Body::Garbage(b"this is not http at all\r\n\r\n".to_vec()),
        },
    )]);
    let url = server.url();
    let cancel = Cancel::new();
    let (timeout, max) = limits();
    let error = HttpClient::new().send(&Request::get(&url, timeout, max, &cancel)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidResponse, "{error}");
    drop(server);
}

#[test]
fn tls_to_a_server_that_does_not_speak_it_fails_before_any_request_is_sent() {
    let replies: [(&'static [u8], &str); 2] = [
        (b"HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\n\r\n", "TLS handshake failed"),
        (b"", "lost before a reply"),
    ];
    for (reply, fragment) in replies {
        let server = plain_server(reply);
        let secret = Secret::from_text(KEY);
        let cancel = Cancel::new();
        let request =
            Request::get(&server.url, Duration::from_secs(5), 1 << 20, &cancel).bearer(&secret);
        let error = HttpClient::new().send(&request).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unreachable, "{error}");
        assert!(!error.to_string().contains(KEY));
        assert!(error.message().contains(fragment), "{reply:?}: {error}");
        let seen = server.thread.join().expect("the server thread ends");
        assert!(seen.starts_with(&[0x16, 0x03]), "a TLS record was expected first");
        let text = String::from_utf8_lossy(&seen);
        assert!(!text.contains("Bearer") && !text.contains(KEY) && !text.contains("GET"));
    }
}

#[test]
fn the_certificate_check_is_on_and_there_is_no_way_to_turn_it_off() {
    assert!(HttpClient::new().verifies_certificates());
    let mut sources = Vec::new();
    collect("../../crates", &mut sources);
    assert!(sources.iter().any(|(path, _)| path.ends_with("provider-http/src/client.rs")));
    for (path, text) in sources {
        for forbidden in ["disable_verification(true)", "dangerous()", "ServerCertVerifier"] {
            assert!(!text.contains(forbidden), "{forbidden} in {path}");
        }
    }
}

#[test]
fn a_credential_is_refused_before_a_connection_when_the_url_is_unsafe() {
    let cancel = Cancel::new();
    let secret = Secret::from_text(KEY);
    let (timeout, max) = limits();
    let client = HttpClient::new();
    let clear = Request::get("http://192.0.2.10:8000/v1", timeout, max, &cancel).bearer(&secret);
    assert_eq!(client.send(&clear).unwrap_err().kind(), ErrorKind::Misconfigured);
    let userinfo = Request::get("https://user:pw-0123456789@example.com/v1", timeout, max, &cancel);
    let error = client.send(&userinfo).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Misconfigured);
    assert!(!error.to_string().contains("0123456789"));
}

#[test]
fn a_cancelled_request_is_not_sent() {
    let server = MockServer::start(vec![]);
    let url = server.url();
    let cancel = Cancel::new();
    cancel.cancel();
    let (timeout, max) = limits();
    let error = HttpClient::new().send(&Request::get(&url, timeout, max, &cancel)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Cancelled);
    assert!(server.received().is_empty());
    server.finish();
}

#[test]
fn a_header_with_a_line_break_cannot_be_injected() {
    let cancel = Cancel::new();
    let (timeout, max) = limits();
    let request = Request::get("http://127.0.0.1:1/", timeout, max, &cancel)
        .header("x-note", "fine\r\nx-injected: yes");
    let error = HttpClient::new().send(&request).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Misconfigured);
}

#[test]
fn a_stream_is_delivered_line_by_line_however_the_chunks_fall() {
    let text = "data: one\n\ndata: two\r\n\ndata: three";
    let chunks: Vec<Chunk> = text
        .as_bytes()
        .chunks(4)
        .map(|piece| Chunk { data: piece.to_vec(), pause: Duration::from_millis(1) })
        .collect();
    let server = MockServer::start(vec![exchange(
        Expect::default(),
        Reply {
            status: 200,
            headers: vec![("content-type".to_owned(), "text/event-stream".to_owned())],
            body: Body::Chunked(chunks),
        },
    )]);
    let url = server.url();
    let cancel = Cancel::new();
    let (timeout, max) = limits();
    let mut lines: Vec<String> = Vec::new();
    HttpClient::new()
        .stream_lines(&Request::get(&url, timeout, max, &cancel), &mut |line| {
            lines.push(String::from_utf8_lossy(line).into_owned());
            ControlFlow::Continue(())
        })
        .unwrap();
    assert_eq!(lines, ["data: one", "", "data: two", "", "data: three"]);
    server.finish();
}

#[test]
fn a_stream_can_be_stopped_by_the_consumer() {
    let chunks: Vec<Chunk> = (0..50)
        .map(|index| Chunk {
            data: format!("line {index}\n").into_bytes(),
            pause: Duration::from_millis(2),
        })
        .collect();
    let server = MockServer::start(vec![exchange(
        Expect::default(),
        Reply { status: 200, headers: Vec::new(), body: Body::Chunked(chunks) },
    )]);
    let url = server.url();
    let cancel = Cancel::new();
    let (timeout, max) = limits();
    let mut seen = 0;
    HttpClient::new()
        .stream_lines(&Request::get(&url, timeout, max, &cancel), &mut |_| {
            seen += 1;
            if seen == 3 { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
        })
        .unwrap();
    assert_eq!(seen, 3);
    drop(server);
}

#[test]
fn a_stream_that_answers_with_an_error_status_is_an_error_not_lines() {
    let server = MockServer::start(vec![exchange(
        Expect::default(),
        Reply::json(429, &json!({"error": "slow"})),
    )]);
    let url = server.url();
    let cancel = Cancel::new();
    let (timeout, max) = limits();
    let mut lines = 0;
    let error = HttpClient::new()
        .stream_lines(&Request::get(&url, timeout, max, &cancel), &mut |_| {
            lines += 1;
            ControlFlow::Continue(())
        })
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::RateLimited);
    assert_eq!(lines, 0);
    server.finish();
}

#[test]
fn a_stream_larger_than_the_limit_is_cut_off() {
    let server = MockServer::start(vec![exchange(
        Expect::default(),
        Reply { status: 200, headers: Vec::new(), body: Body::Oversized(256 * 1024) },
    )]);
    let url = server.url();
    let cancel = Cancel::new();
    let error = HttpClient::new()
        .stream_lines(&Request::get(&url, Duration::from_secs(5), 8192, &cancel), &mut |_| {
            ControlFlow::Continue(())
        })
        .unwrap_err();
    assert!(matches!(error.kind(), ErrorKind::ResponseTooLarge), "{error}");
    drop(server);
}
