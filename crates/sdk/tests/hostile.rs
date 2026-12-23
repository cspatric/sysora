#![allow(clippy::unwrap_used, clippy::panic)]

use std::io::{self, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use sysora_sdk::{Client, FollowStart, IncidentQuery, Limits, SdkError};
use tempfile::TempDir;

struct Script {
    _dir: TempDir,
    socket: PathBuf,
    connections: Arc<AtomicUsize>,
    done: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Script {
    fn client(&self, limits: Limits) -> Client {
        Client::unix(&self.socket, "acme").unwrap().with_limits(limits).unwrap()
    }

    fn finish(mut self) -> usize {
        self.done.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            worker.join().unwrap();
        }
        self.connections.load(Ordering::SeqCst)
    }
}

impl Drop for Script {
    fn drop(&mut self) {
        self.done.store(true, Ordering::SeqCst);
    }
}

fn read_request(stream: &mut UnixStream) -> String {
    let mut data = Vec::new();
    let mut byte = [0_u8; 1];
    while !data.ends_with(b"\r\n\r\n") && data.len() < 16 * 1024 {
        match stream.read(&mut byte) {
            Ok(1) => data.push(byte[0]),
            _ => break,
        }
    }
    String::from_utf8_lossy(&data).into_owned()
}

fn serve(mut handler: impl FnMut(usize, &str, &mut UnixStream) + Send + 'static) -> Script {
    let dir = TempDir::new().unwrap();
    let socket = dir.path().join("hostile.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let connections = Arc::new(AtomicUsize::new(0));
    let done = Arc::new(AtomicBool::new(false));
    let counter = Arc::clone(&connections);
    let stop = Arc::clone(&done);
    let worker = thread::spawn(move || {
        loop {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let index = counter.fetch_add(1, Ordering::SeqCst);
                    stream.set_nonblocking(false).unwrap();
                    stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                    stream.set_write_timeout(Some(Duration::from_secs(3))).unwrap();
                    let request = read_request(&mut stream);
                    handler(index, &request, &mut stream);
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
    Script { _dir: dir, socket, connections, done, worker: Some(worker) }
}

fn limits() -> Limits {
    Limits {
        connect_timeout: Duration::from_secs(2),
        request_timeout: Duration::from_secs(2),
        body_timeout: Duration::from_secs(2),
        ..Limits::default()
    }
}

fn reply(stream: &mut UnixStream, status: &str, extra: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
}

fn flood(stream: &mut UnixStream, written: &AtomicUsize, ceiling: usize) {
    let chunk = vec![b'a'; 65536];
    while written.load(Ordering::SeqCst) < ceiling {
        match stream.write(&chunk) {
            Ok(count) => {
                written.fetch_add(count, Ordering::SeqCst);
            }
            Err(_) => break,
        }
    }
}

#[test]
fn a_body_larger_than_the_cap_is_refused_before_it_is_read() {
    let written = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&written);
    let script = serve(move |_, _, stream| {
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1073741824\r\n\r\n");
        flood(stream, &counter, 16 * 1024 * 1024);
    });
    let client = script.client(Limits { max_body_bytes: 1024 * 1024, ..limits() });
    let error = client.status().unwrap_err();
    assert!(matches!(error, SdkError::TooLarge { limit } if limit == 1024 * 1024), "{error:?}");
    script.finish();
    assert!(written.load(Ordering::SeqCst) < 2 * 1024 * 1024);
}

#[test]
fn bytes_after_the_declared_length_are_never_part_of_the_reply() {
    let script = serve(|_, _, stream| {
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}");
        let junk = vec![b'z'; 65536];
        for _ in 0..64 {
            if stream.write_all(&junk).is_err() {
                break;
            }
        }
    });
    let client = script.client(Limits { max_body_bytes: 16, ..limits() });
    assert_eq!(client.status().unwrap().version, "");
    script.finish();
}

#[test]
fn a_reply_with_no_length_is_refused_without_reading_its_body() {
    let written = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&written);
    let script = serve(move |_, _, stream| {
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
        flood(stream, &counter, 16 * 1024 * 1024);
    });
    let client = script.client(limits());
    let started = Instant::now();
    let error = client.status().unwrap_err();
    assert!(matches!(error, SdkError::Protocol(_)), "{error:?}");
    assert!(started.elapsed() < Duration::from_secs(1));
    script.finish();
    assert!(written.load(Ordering::SeqCst) < 2 * 1024 * 1024);
}

#[test]
fn a_body_shorter_than_its_length_is_refused() {
    let script = serve(|_, _, stream| {
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n0123456789");
    });
    let error = script.client(limits()).status().unwrap_err();
    assert!(matches!(error, SdkError::Protocol(_)), "{error:?}");
    script.finish();
}

#[test]
fn malformed_and_wrongly_shaped_json_is_a_json_error() {
    let deep = format!("{}{}", "[".repeat(5000), "]".repeat(5000));
    let bodies = [
        "not json".to_owned(),
        String::new(),
        "[1,2,3]".to_owned(),
        r#"{"tenants": 5}"#.to_owned(),
        r#"{"tenants": [1]}"#.to_owned(),
        "null".to_owned(),
        r#"{"tenants":["a"]"#.to_owned(),
        deep,
    ];
    let count = bodies.len();
    let script =
        serve(move |index, _, stream| reply(stream, "200 OK", "", bodies[index].as_bytes()));
    let client = script.client(limits());
    for index in 0..count {
        let error = client.tenants().unwrap_err();
        assert!(matches!(error, SdkError::Json(_)), "{index}: {error:?}");
    }
    assert_eq!(script.finish(), count);
}

#[test]
fn a_redirect_is_reported_and_never_followed() {
    let codes = [301_u16, 302, 303, 307, 308];
    let script = serve(move |index, _, stream| {
        let status = format!("{} Moved", codes[index % codes.len()]);
        reply(stream, &status, "Location: http://192.0.2.1/elsewhere\r\n", b"");
    });
    let client = script.client(limits());
    for code in codes {
        let error = client.status().unwrap_err();
        assert!(matches!(error, SdkError::Redirect { status } if status == code), "{error:?}");
    }
    assert_eq!(script.finish(), codes.len());
}

#[test]
fn a_silent_server_times_out_on_the_request() {
    let script = serve(|_, _, _| thread::sleep(Duration::from_millis(1500)));
    let client = script.client(Limits { request_timeout: Duration::from_millis(300), ..limits() });
    let started = Instant::now();
    let error = client.status().unwrap_err();
    assert!(matches!(error, SdkError::Timeout("request")), "{error:?}");
    assert!(started.elapsed() < Duration::from_millis(1200));
    script.finish();
}

#[test]
fn a_head_that_trickles_cannot_stretch_the_request_deadline() {
    let script = serve(|_, _, stream| {
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\n");
        for _ in 0..30 {
            if stream.write_all(b"X").is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
    });
    let client = script.client(Limits { request_timeout: Duration::from_millis(300), ..limits() });
    let started = Instant::now();
    let error = client.status().unwrap_err();
    assert!(matches!(error, SdkError::Timeout("request")), "{error:?}");
    assert!(started.elapsed() < Duration::from_millis(1500));
    script.finish();
}

#[test]
fn a_body_that_trickles_cannot_stretch_the_body_deadline() {
    let script = serve(|_, _, stream| {
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n01234");
        for _ in 0..40 {
            if stream.write_all(b"x").is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
    });
    let client = script.client(Limits { body_timeout: Duration::from_millis(400), ..limits() });
    let started = Instant::now();
    let error = client.status().unwrap_err();
    assert!(matches!(error, SdkError::Timeout("body")), "{error:?}");
    assert!(started.elapsed() < Duration::from_millis(2000));
    script.finish();
}

#[test]
fn unexpected_statuses_become_typed_errors_with_clean_messages() {
    let long = format!(r#"{{"error":"{}"}}"#, "x".repeat(5000));
    let cases: Vec<(&'static str, String)> = vec![
        ("500 Internal Server Error", r#"{"error":"boom\u001b[31m\u0007"}"#.to_owned()),
        ("403 Forbidden", r#"{"error":"another tenant"}"#.to_owned()),
        ("404 Not Found", r#"{"error":"no such route"}"#.to_owned()),
        ("401 Unauthorized", "plain text".to_owned()),
        ("429 Too Many Requests", long),
        ("503 Service Unavailable", String::new()),
        ("204 No Content", String::new()),
    ];
    let count = cases.len();
    let script = serve(move |index, _, stream| {
        let (status, body) = &cases[index];
        reply(stream, status, "", body.as_bytes());
    });
    let client = script.client(limits());
    let mut errors = Vec::new();
    for _ in 0..count {
        errors.push(client.hosts_page(None).unwrap_err());
    }
    assert!(
        matches!(&errors[0], SdkError::Status { status: 500, message } if message == "boom[31m")
    );
    assert!(matches!(&errors[1], SdkError::Forbidden { message } if message == "another tenant"));
    assert!(
        matches!(&errors[2], SdkError::Status { status: 404, message } if message == "no such route")
    );
    assert!(matches!(&errors[3], SdkError::Status { status: 401, message } if message.is_empty()));
    assert!(
        matches!(&errors[4], SdkError::Status { status: 429, message } if message.chars().count() == 200)
    );
    assert!(matches!(&errors[5], SdkError::Status { status: 503, .. }));
    assert!(matches!(&errors[6], SdkError::Status { status: 204, .. }));
    assert_eq!(script.finish(), count);
}

#[test]
fn a_missing_host_or_case_is_none_and_every_other_route_reports_the_404() {
    let script =
        serve(|_, _, stream| reply(stream, "404 Not Found", "", br#"{"error":"unknown"}"#));
    let client = script.client(limits());
    assert!(client.host_status("h").unwrap().is_none());
    assert!(client.case_file("h", "i").unwrap().is_none());
    assert!(matches!(client.status().unwrap_err(), SdkError::Status { status: 404, .. }));
    assert!(matches!(client.hosts_page(None).unwrap_err(), SdkError::Status { status: 404, .. }));
    assert!(matches!(
        client.incidents_page(&IncidentQuery::default(), None).unwrap_err(),
        SdkError::Status { status: 404, .. }
    ));
    script.finish();
}

#[test]
fn a_head_that_never_ends_or_is_too_long_is_refused() {
    let written = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&written);
    let script = serve(move |index, _, stream| {
        if index == 0 {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nX-Endless: ");
            flood(stream, &counter, 16 * 1024 * 1024);
        } else {
            let head = format!(
                "HTTP/1.1 200 OK\r\nX-Long: {}\r\nContent-Length: 2\r\n\r\n{{}}",
                "a".repeat(20_000)
            );
            let _ = stream.write_all(head.as_bytes());
        }
    });
    let client = script.client(limits());
    for _ in 0..2 {
        let error = client.status().unwrap_err();
        assert!(matches!(error, SdkError::TooLarge { limit } if limit == 16 * 1024), "{error:?}");
    }
    script.finish();
    assert!(written.load(Ordering::SeqCst) < 2 * 1024 * 1024);
}

#[test]
fn malformed_replies_are_protocol_errors() {
    let replies: Vec<&'static [u8]> = vec![
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 2\r\n\r\n{}",
        b"HTTP/1.1 100 Continue\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}",
        b"garbage\r\n\r\n",
        b"\r\n\r\n",
        b"",
        b"HTTP/1.1 200 OK\r\nContent-Length: abc\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length: -5\r\n\r\n",
        b"HTTP/2 200 OK\r\n\r\n",
        b"HTTP/1.1 200 OK\nContent-Length: 2\n\n{}",
        b"HTTP/1.1 200 OK\r\n folded: header\r\nContent-Length: 2\r\n\r\n{}",
        b"HTTP/1.1 2000 OK\r\nContent-Length: 2\r\n\r\n{}",
    ];
    let count = replies.len();
    let script = serve(move |index, _, stream| {
        let _ = stream.write_all(replies[index]);
    });
    let client = script.client(limits());
    for index in 0..count {
        let error = client.status().unwrap_err();
        assert!(matches!(error, SdkError::Protocol(_)), "{index}: {error:?}");
    }
    assert_eq!(script.finish(), count);
}

fn hosts_script(body: impl Fn(usize) -> String + Send + 'static) -> Script {
    serve(move |index, _, stream| reply(stream, "200 OK", "", body(index).as_bytes()))
}

#[test]
fn a_cursor_that_does_not_advance_or_is_too_long_stops_the_listing() {
    let script = hosts_script(|_| r#"{"hosts":[],"next":"x"}"#.to_owned());
    let error = script.client(limits()).hosts().unwrap_err();
    assert!(matches!(error, SdkError::Protocol(_)), "{error:?}");
    assert_eq!(script.finish(), 1);

    let script = hosts_script(|_| r#"{"hosts":[{"host_id":"a"}],"next":"a"}"#.to_owned());
    let error = script.client(limits()).hosts().unwrap_err();
    assert!(matches!(error, SdkError::Protocol(_)), "{error:?}");
    assert_eq!(script.finish(), 2);

    let long = "n".repeat(2000);
    let script =
        hosts_script(move |_| format!(r#"{{"hosts":[{{"host_id":"a"}}],"next":"{long}"}}"#));
    let error = script.client(limits()).hosts().unwrap_err();
    assert!(matches!(error, SdkError::Protocol(_)), "{error:?}");
    assert_eq!(script.finish(), 1);

    let script = hosts_script(|_| r#"{"incidents":[],"next":""}"#.to_owned());
    let error = script.client(limits()).incidents(&IncidentQuery::default()).unwrap_err();
    assert!(matches!(error, SdkError::Protocol(_)), "{error:?}");
    assert_eq!(script.finish(), 1);

    let long = "n".repeat(2000);
    let script = hosts_script(move |_| {
        format!(r#"{{"incidents":[{{"host_id":"h","id":"i","state":"open"}}],"next":"{long}"}}"#)
    });
    let error = script.client(limits()).incidents(&IncidentQuery::default()).unwrap_err();
    assert!(matches!(error, SdkError::Protocol(_)), "{error:?}");
    assert_eq!(script.finish(), 1);
}

#[test]
fn endless_pages_stop_at_the_item_bound() {
    let script = hosts_script(|index| {
        format!(
            r#"{{"hosts":[{{"host_id":"a{index}"}},{{"host_id":"b{index}"}}],"next":"c{index}"}}"#
        )
    });
    let client = script.client(Limits { page_size: 2, max_items: 5, ..limits() });
    let listing = client.hosts().unwrap();
    assert_eq!(listing.items.len(), 5);
    assert!(listing.truncated);
    assert_eq!(script.finish(), 3);

    let script = hosts_script(|index| {
        format!(
            r#"{{"incidents":[{{"host_id":"h","id":"a{index}","state":"open"}},{{"host_id":"h","id":"b{index}","state":"open"}}],"next":"{index}.61.61"}}"#
        )
    });
    let client = script.client(Limits { page_size: 2, max_items: 4, ..limits() });
    let listing = client.incidents(&IncidentQuery::default()).unwrap();
    assert_eq!(listing.items.len(), 4);
    assert!(listing.truncated);
    assert_eq!(script.finish(), 2);
}

#[test]
fn rows_without_an_id_or_state_are_a_json_error() {
    for body in [
        r#"{"incidents":[{"host_id":"h","id":"i"}]}"#,
        r#"{"incidents":[{"id":"i","state":"open"}]}"#,
        r#"{"incidents":"none"}"#,
        r#"{"hosts":[{"name":"no id"}]}"#,
    ] {
        let script = hosts_script(move |_| body.to_owned());
        let client = script.client(limits());
        let error = if body.contains("incidents") {
            client.incidents(&IncidentQuery::default()).unwrap_err()
        } else {
            client.hosts().unwrap_err()
        };
        assert!(matches!(error, SdkError::Json(_)), "{body}: {error:?}");
        script.finish();
    }
}

#[test]
fn a_follower_refuses_a_feed_with_no_or_an_oversized_cursor_and_stops_at_its_budget() {
    let script = hosts_script(|_| r#"{"incidents":[]}"#.to_owned());
    let mut follower =
        script.client(limits()).follow(IncidentQuery::default(), FollowStart::Beginning).unwrap();
    let error = follower.poll(&AtomicBool::new(false)).unwrap_err();
    assert!(matches!(error, SdkError::Protocol(_)), "{error:?}");
    assert_eq!(follower.cursor(), "0..");
    script.finish();

    let long = "n".repeat(2000);
    let script = hosts_script(move |_| format!(r#"{{"incidents":[],"next":"{long}"}}"#));
    let mut follower =
        script.client(limits()).follow(IncidentQuery::default(), FollowStart::Head).unwrap();
    let error = follower.poll(&AtomicBool::new(false)).unwrap_err();
    assert!(matches!(error, SdkError::Protocol(_)), "{error:?}");
    assert_eq!(follower.cursor(), "head");
    script.finish();

    let script = hosts_script(|index| {
        format!(
            r#"{{"incidents":[{{"host_id":"h","id":"a{index}","state":"open"}},{{"host_id":"h","id":"b{index}","state":"open"}}],"next":"{index}.61.61"}}"#
        )
    });
    let client = script.client(Limits { page_size: 2, max_items: 4, ..limits() });
    let mut follower = client.follow(IncidentQuery::default(), FollowStart::Beginning).unwrap();
    let seen = follower.poll(&AtomicBool::new(false)).unwrap().unwrap();
    assert_eq!(seen.len(), 4);
    assert_eq!(follower.cursor(), "1.61.61");
    assert_eq!(script.finish(), 2);
}

#[test]
fn the_request_is_a_plain_get_and_every_identifier_is_percent_encoded() {
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&seen);
    let script = serve(move |_, request, stream| {
        sink.lock().unwrap().push(request.to_owned());
        reply(stream, "200 OK", "", br#"{"hosts":[]}"#);
    });
    let client = script.client(limits());
    assert!(client.host("a b&c=d/../x?y\r\nInjected: 1").unwrap().is_none());
    assert_eq!(client.hosts_page(Some("after me")).unwrap().hosts.len(), 0);
    assert!(matches!(client.host(&"h".repeat(600)).unwrap_err(), SdkError::Config(_)));
    assert!(matches!(client.incident("h", "").unwrap_err(), SdkError::Config(_)));
    assert_eq!(script.finish(), 2);
    let seen = seen.lock().unwrap();
    assert_eq!(
        seen[0],
        "GET /v1/hosts?tenant=acme&host=a%20b%26c%3Dd%2F..%2Fx%3Fy%0D%0AInjected%3A%201&limit=1 HTTP/1.1\r\nHost: sysora-hub\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
    );
    assert_eq!(
        seen[1],
        "GET /v1/hosts?tenant=acme&limit=100&after=after%20me HTTP/1.1\r\nHost: sysora-hub\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
    );
}

#[test]
fn a_client_for_the_local_socket_needs_a_tenant_and_every_tenant_is_checked() {
    assert!(Client::unix("/nonexistent", "").is_err());
    assert!(Client::unix("/nonexistent", "a b").is_err());
    assert!(Client::unix("/nonexistent", &"t".repeat(65)).is_err());
    assert!(Client::unix("/nonexistent", "acme\r\nX: y").is_err());
    assert!(Client::unix("/nonexistent", "acme-1.eu_west").is_ok());
}
