#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::io::Write;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;
use support::{
    Environment, Mock, channel, event, hidden, notifier, respond, settings, settled, stats,
};
use sysora_notify::{Level, Notifier};

const TOKEN: &str = "tok-0123456789abcdef";
const ROUTING: &str = "R0UT1NGKEY0123456789abcdef0123456";

#[test]
fn a_webhook_is_posted_as_json_with_a_bearer_token() {
    let mock = Mock::answering(200);
    let environment = Environment::with(&[("TOKEN", TOKEN)]);
    let text = channel("c1", "webhook", &mock.url("/hook"), "token_ref = \"env:TOKEN\"");
    let notifier = notifier(&text, &environment);
    notifier.offer(&event("inc-1", Level::Critical, false, 5_000));
    assert!(settled(&notifier, "c1", |counters| counters.sent == 1));
    let request = &mock.requests()[0];
    assert_eq!((request.method.as_str(), request.path.as_str()), ("POST", "/hook"));
    assert_eq!(request.header("content-type"), Some("application/json"));
    assert_eq!(request.header("authorization"), Some(format!("Bearer {TOKEN}").as_str()));
    let body = request.json();
    assert_eq!(body["schema"], "sysora.notification/1");
    assert_eq!(body["event"], "opened");
    assert_eq!(body["tenant"], "acme");
    assert_eq!(body["host"]["name"], "web-1");
    assert_eq!(body["incident"]["id"], "inc-1");
    assert_eq!(body["incident"]["severity"], "critical");
    let snapshot = stats(&notifier, "c1");
    assert_eq!((snapshot.counters.queued, snapshot.counters.failed), (1, 0));
    assert!(snapshot.last_sent_ms.is_some());
    assert_eq!(snapshot.last_error, None);
}

#[test]
fn slack_and_teams_messages_arrive_with_their_documented_fields() {
    let mock = Mock::answering(200);
    let (slack_url, teams_url) =
        (mock.url("/services/T000/B000/slackpart"), mock.url("/webhook/teamspart"));
    let environment = Environment::with(&[("SLACK", &slack_url), ("TEAMS", &teams_url)]);
    let text = format!(
        "{}{}",
        hidden("chat", "slack", "url_ref = \"env:SLACK\""),
        hidden("teams", "teams", "url_ref = \"env:TEAMS\""),
    );
    let notifier = notifier(&text, &environment);
    notifier.offer(&event("inc-1", Level::Warning, false, 5_000));
    assert!(settled(&notifier, "chat", |counters| counters.sent == 1));
    assert!(settled(&notifier, "teams", |counters| counters.sent == 1));
    let requests = mock.requests();
    let slack = requests.iter().find(|seen| seen.path.contains("slackpart")).unwrap().json();
    assert!(slack["text"].as_str().unwrap().contains("[WARNING] Incident opened on web-1"));
    let teams = requests.iter().find(|seen| seen.path.contains("teamspart")).unwrap().json();
    assert_eq!(teams["@type"], "MessageCard");
    assert_eq!(teams["sections"][0]["facts"][0]["name"], "Host");
}

#[test]
fn a_secret_url_never_shows_up_in_errors_or_statistics() {
    let mock = Mock::start(|_, seen, stream| {
        let echo = format!("the path {} was refused for {:?}", seen.path, seen.headers);
        respond(stream, 400, &[], echo.as_bytes());
    });
    let secret_url = mock.url("/services/T000/B000/TOPSECRETPART");
    let environment = Environment::with(&[("HOOK", &secret_url)]);
    let text = hidden("chat", "slack", "url_ref = \"env:HOOK\"");
    let notifier = notifier(&text, &environment);
    notifier.offer(&event("inc-1", Level::Critical, false, 5_000));
    assert!(settled(&notifier, "chat", |counters| counters.failed == 1));
    let snapshot = stats(&notifier, "chat");
    let error = snapshot.last_error.clone().unwrap();
    assert!(error.starts_with("bad_request"), "{error}");
    let shown = format!("{snapshot:?}{}", serde_json::to_string(&snapshot).unwrap());
    assert!(!shown.contains("TOPSECRETPART") && !shown.contains("T000"), "{shown}");
}

#[test]
fn a_client_error_is_final() {
    let mock = Mock::answering(400);
    let environment = Environment::default();
    let notifier = notifier(&channel("c1", "webhook", &mock.url("/hook"), ""), &environment);
    notifier.offer(&event("inc-1", Level::Critical, false, 5_000));
    assert!(settled(&notifier, "c1", |counters| counters.failed == 1));
    thread::sleep(Duration::from_millis(100));
    let counters = stats(&notifier, "c1").counters;
    assert_eq!((counters.retried, counters.sent, counters.failed), (0, 0, 1));
    assert_eq!(mock.count(), 1);
}

#[test]
fn a_server_error_is_retried_until_it_works() {
    let mock = Mock::start(|index, _, stream| {
        let status = if index < 2 { 503 } else { 200 };
        respond(stream, status, &[], b"later");
    });
    let environment = Environment::default();
    let notifier = notifier(&channel("c1", "webhook", &mock.url("/hook"), ""), &environment);
    notifier.offer(&event("inc-1", Level::Critical, false, 5_000));
    assert!(settled(&notifier, "c1", |counters| counters.sent == 1));
    let counters = stats(&notifier, "c1").counters;
    assert_eq!((counters.retried, counters.failed), (2, 0));
    assert_eq!(mock.count(), 3);
    let bodies: Vec<Value> = mock.requests().iter().map(support::Seen::json).collect();
    assert!(bodies.iter().all(|body| body["id"] == bodies[0]["id"]));
}

#[test]
fn retries_are_bounded_by_the_setting() {
    let mock = Mock::answering(500);
    let environment = Environment::default();
    let text = channel("c1", "webhook", &mock.url("/hook"), "retries = 2");
    let notifier = notifier(&text, &environment);
    notifier.offer(&event("inc-1", Level::Critical, false, 5_000));
    assert!(settled(&notifier, "c1", |counters| counters.failed == 1));
    thread::sleep(Duration::from_millis(100));
    let snapshot = stats(&notifier, "c1");
    assert_eq!((snapshot.counters.retried, snapshot.counters.sent), (2, 0));
    assert_eq!(mock.count(), 3);
    assert!(snapshot.last_error.unwrap().starts_with("unavailable"));
}

#[test]
fn a_retry_after_header_is_honoured_before_the_next_attempt() {
    let mock = Mock::start(|index, _, stream| {
        if index == 0 {
            respond(stream, 429, &[("Retry-After", "1")], b"slow down");
        } else {
            respond(stream, 200, &[], b"ok");
        }
    });
    let environment = Environment::default();
    let notifier = notifier(&channel("c1", "webhook", &mock.url("/hook"), ""), &environment);
    let started = Instant::now();
    notifier.offer(&event("inc-1", Level::Critical, false, 5_000));
    assert!(settled(&notifier, "c1", |counters| counters.sent == 1));
    assert!(started.elapsed() >= Duration::from_millis(900), "{:?}", started.elapsed());
    assert_eq!(stats(&notifier, "c1").counters.retried, 1);
}

#[test]
fn a_silent_server_ends_in_a_timeout_that_is_retried_once() {
    let mock = Mock::start(|_, _, _| thread::sleep(Duration::from_secs(4)));
    let environment = Environment::default();
    let text = channel("c1", "webhook", &mock.url("/hook"), "timeout = \"1s\"\nretries = 1");
    let notifier = notifier(&text, &environment);
    notifier.offer(&event("inc-1", Level::Critical, false, 5_000));
    assert!(settled(&notifier, "c1", |counters| counters.failed == 1));
    assert_eq!(mock.count(), 2);
    let snapshot = stats(&notifier, "c1");
    assert_eq!(snapshot.counters.retried, 1);
    assert!(snapshot.last_error.unwrap().starts_with("timeout"));
}

#[test]
fn a_redirect_to_another_host_is_refused_and_never_followed() {
    let elsewhere = Mock::answering(200);
    let target = elsewhere.url("/stolen");
    let mock = Mock::start(move |_, _, stream| {
        respond(stream, 302, &[("Location", target.as_str())], b"moved");
    });
    let environment = Environment::default();
    let notifier = notifier(&channel("c1", "webhook", &mock.url("/hook"), ""), &environment);
    notifier.offer(&event("inc-1", Level::Critical, false, 5_000));
    assert!(settled(&notifier, "c1", |counters| counters.failed == 1));
    thread::sleep(Duration::from_millis(200));
    assert_eq!((mock.count(), elsewhere.count()), (1, 0));
    let snapshot = stats(&notifier, "c1");
    assert_eq!(snapshot.counters.retried, 0);
    assert!(snapshot.last_error.unwrap().starts_with("invalid_response"));
}

#[test]
fn a_slow_body_is_cut_by_the_timeout_that_covers_the_whole_reply() {
    let mock = Mock::start(|_, _, stream| {
        let _ = stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n");
        for _ in 0..40 {
            if stream.write_all(b"x").and_then(|()| stream.flush()).is_err() {
                return;
            }
            thread::sleep(Duration::from_millis(300));
        }
    });
    let environment = Environment::default();
    let text = channel("c1", "webhook", &mock.url("/hook"), "timeout = \"1s\"\nretries = 0");
    let notifier = notifier(&text, &environment);
    let started = Instant::now();
    notifier.offer(&event("inc-1", Level::Critical, false, 5_000));
    assert!(settled(&notifier, "c1", |counters| counters.failed == 1));
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    assert!(stats(&notifier, "c1").last_error.unwrap().starts_with("timeout"));
}

#[test]
fn an_oversized_reply_fails_without_a_retry() {
    let mock = Mock::start(|_, _, stream| respond(stream, 200, &[], &vec![b'x'; 200_000]));
    let environment = Environment::default();
    let notifier = notifier(&channel("c1", "webhook", &mock.url("/hook"), ""), &environment);
    notifier.offer(&event("inc-1", Level::Critical, false, 5_000));
    assert!(settled(&notifier, "c1", |counters| counters.failed == 1));
    thread::sleep(Duration::from_millis(100));
    let snapshot = stats(&notifier, "c1");
    assert_eq!((snapshot.counters.retried, mock.count()), (0, 1));
    assert!(snapshot.last_error.unwrap().starts_with("response_too_large"));
}

#[test]
fn pagerduty_sends_the_routing_key_and_never_reveals_it() {
    let mock = Mock::start(|_, seen, stream| {
        let echo = format!("refused {}", String::from_utf8_lossy(&seen.body));
        respond(stream, 400, &[], echo.as_bytes());
    });
    let environment = Environment::with(&[("ROUTING", ROUTING)]);
    let text =
        channel("pd", "pagerduty", &mock.url("/v2/enqueue"), "routing_key_ref = \"env:ROUTING\"");
    let notifier = notifier(&text, &environment);
    notifier.offer(&event("inc-1", Level::Critical, false, 5_000));
    assert!(settled(&notifier, "pd", |counters| counters.failed == 1));
    let sent = mock.requests()[0].json();
    assert_eq!(sent["routing_key"], ROUTING);
    assert_eq!(sent["event_action"], "trigger");
    assert_eq!(sent["dedup_key"], "sysora/acme/h_1/inc-1");
    let snapshot = stats(&notifier, "pd");
    let shown = format!("{snapshot:?}{}", serde_json::to_string(&snapshot).unwrap());
    assert!(!shown.contains("R0UT1NGKEY"), "{shown}");
}

#[test]
fn the_destination_is_checked_again_when_a_secret_url_changes() {
    let mock = Mock::answering(200);
    let good_url = mock.url("/services/ok");
    let environment = Environment::with(&[("HOOK", &good_url)]);
    let text = hidden("chat", "slack", "url_ref = \"env:HOOK\"");
    let notifier = notifier(&text, &environment);
    notifier.offer(&event("inc-1", Level::Critical, false, 5_000));
    assert!(settled(&notifier, "chat", |counters| counters.sent == 1));
    for (failures, url) in
        [(1_u64, "https://elsewhere.example.net/hook"), (2_u64, "http://hooks.example.com/hook")]
    {
        environment.set("HOOK", url);
        notifier.offer(&event(&format!("inc-{}", failures + 1), Level::Critical, false, 6_000));
        assert!(settled(&notifier, "chat", |counters| counters.failed == failures));
    }
    assert_eq!(mock.count(), 1);
    assert!(stats(&notifier, "chat").last_error.unwrap().starts_with("egress_refused"));
}

#[test]
fn a_token_that_stops_resolving_fails_the_delivery_without_sending() {
    let mock = Mock::answering(200);
    let environment = Environment::with(&[("TOKEN", TOKEN)]);
    let text = channel("c1", "webhook", &mock.url("/hook"), "token_ref = \"env:TOKEN\"");
    let notifier = notifier(&text, &environment);
    environment.remove("TOKEN");
    notifier.offer(&event("inc-1", Level::Critical, false, 5_000));
    assert!(settled(&notifier, "c1", |counters| counters.failed == 1));
    assert_eq!(mock.count(), 0);
    let error = stats(&notifier, "c1").last_error.unwrap();
    assert!(error.starts_with("credential") && !error.contains(TOKEN), "{error}");
}

#[test]
fn start_fails_on_a_secret_that_does_not_resolve_and_names_the_channel() {
    let environment = Environment::default();
    let text = channel("c1", "webhook", "http://127.0.0.1:9/hook", "token_ref = \"env:MISSING\"");
    let error = Notifier::start(&settings(&text), environment.resolver()).unwrap_err().to_string();
    assert!(error.contains("c1") && error.contains("token_ref"), "{error}");
    assert!(!error.contains("127.0.0.1"), "{error}");
}

#[test]
fn an_empty_configuration_starts_a_notifier_with_no_channels() {
    let notifier = Notifier::start(&settings(""), Environment::default().resolver()).unwrap();
    assert_eq!(notifier.channel_names(), Vec::<String>::new());
    assert_eq!(notifier.offer(&event("inc-1", Level::Critical, false, 1)), Vec::new());
    assert_eq!(notifier.stats(), Vec::new());
}
