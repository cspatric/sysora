#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::sync::Mutex;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use support::{Environment, Mock, exporter, log, point, respond, wait_until};
use sysora_otel::{Exporter, Severity, Value};

fn settled(exporter: &Exporter, done: impl Fn(&sysora_otel::Counters) -> bool) -> bool {
    wait_until(Duration::from_secs(15), || done(&exporter.stats().counters))
}

#[test]
fn logs_and_metrics_are_posted_to_the_otlp_paths_as_json() {
    let mock = Mock::answering(200);
    let environment = Environment::with(&[("OTLP_TOKEN", "tok-0123456789abcdef")]);
    let extra =
        "token_ref = \"env:OTLP_TOKEN\"\nresource = { \"deployment.environment\" = \"prod\" }";
    let exporter = exporter(&mock.url(""), extra, &environment);
    exporter.log(log("a"));
    exporter.log(log("b"));
    exporter.metric(point("sysora.agent.incidents.open", 2));
    assert!(settled(&exporter, |counters| counters.exported == 3));
    let requests = mock.requests();
    let logs = requests.iter().find(|seen| seen.path == "/v1/logs").unwrap();
    let metrics = requests.iter().find(|seen| seen.path == "/v1/metrics").unwrap();
    for seen in [logs, metrics] {
        assert_eq!(seen.method, "POST");
        assert_eq!(seen.header("content-type"), Some("application/json"));
        assert_eq!(seen.header("authorization"), Some("Bearer tok-0123456789abcdef"));
    }
    let body = logs.json();
    let resource = body["resourceLogs"][0]["resource"]["attributes"].as_array().unwrap();
    let keys: Vec<&str> = resource.iter().map(|item| item["key"].as_str().unwrap()).collect();
    assert_eq!(keys, ["service.name", "service.version", "deployment.environment"]);
    assert_eq!(resource[0]["value"]["stringValue"], "sysora-hub");
    let records = body["resourceLogs"][0]["scopeLogs"][0]["logRecords"].as_array().unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0]["severityNumber"], 13);
    assert_eq!(records[0]["timeUnixNano"], "1700000000000000000");
    assert_eq!(records[0]["body"]["stringValue"], "incident a");
    let gauge = &metrics.json()["resourceMetrics"][0]["scopeMetrics"][0]["metrics"][0];
    assert_eq!(gauge["name"], "sysora.agent.incidents.open");
    assert_eq!(gauge["gauge"]["dataPoints"][0]["asInt"], "2");
    let counters = exporter.stats().counters;
    assert_eq!((counters.queued, counters.failed, counters.dropped), (3, 0, 0));
    assert!(exporter.stats().last_export_ms.is_some());
}

#[test]
fn a_custom_token_header_carries_the_raw_value() {
    let mock = Mock::answering(200);
    let environment = Environment::with(&[("KEY", "key-0123456789abcdef")]);
    let extra = "token_ref = \"env:KEY\"\ntoken_header = \"x-api-key\"";
    let exporter = exporter(&mock.url(""), extra, &environment);
    exporter.log(log("a"));
    assert!(settled(&exporter, |counters| counters.exported == 1));
    let seen = &mock.requests()[0];
    assert_eq!(seen.header("x-api-key"), Some("key-0123456789abcdef"));
    assert_eq!(seen.header("authorization"), None);
}

#[test]
fn a_full_batch_is_sent_at_once_without_waiting_for_the_flush_interval() {
    let mock = Mock::answering(200);
    let environment = Environment::default();
    let exporter = exporter(&mock.url(""), "batch = 5\nflush_interval = \"60s\"", &environment);
    let started = Instant::now();
    for index in 0..5 {
        exporter.log(log(&format!("i{index}")));
    }
    assert!(settled(&exporter, |counters| counters.exported == 5));
    assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
    assert_eq!(mock.count(), 1);
}

#[test]
fn a_full_queue_drops_the_oldest_items_and_counts_them() {
    let (release, gate) = mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let mock = Mock::start(move |index, _, stream| {
        if index == 0 {
            let _ = gate.lock().unwrap().recv_timeout(Duration::from_secs(20));
        }
        respond(stream, 200, &[], b"{}");
    });
    let environment = Environment::default();
    let exporter =
        exporter(&mock.url(""), "queue = 2\nbatch = 2\nflush_interval = \"60s\"", &environment);
    exporter.log(log("first"));
    exporter.log(log("second"));
    assert!(mock.wait_for(1));
    assert!(wait_until(Duration::from_secs(5), || exporter.stats().queue_depth == 0));
    for id in ["third", "fourth", "fifth", "sixth"] {
        exporter.log(log(id));
    }
    let stats = exporter.stats();
    assert_eq!((stats.queue_depth, stats.counters.dropped), (2, 2));
    release.send(()).unwrap();
    assert!(settled(&exporter, |counters| counters.exported == 4));
    let last = mock.requests()[1].json().to_string();
    assert!(last.contains("fifth") && last.contains("sixth"), "{last}");
    assert!(!last.contains("third") && !last.contains("fourth"), "{last}");
}

#[test]
fn a_server_error_is_retried_and_a_client_error_is_final() {
    let flaky = Mock::start(|index, _, stream| {
        let status = if index < 2 { 503 } else { 200 };
        respond(stream, status, &[], b"later");
    });
    let environment = Environment::default();
    let exporter_ok = exporter(&flaky.url(""), "", &environment);
    exporter_ok.log(log("a"));
    assert!(settled(&exporter_ok, |counters| counters.exported == 1));
    let counters = exporter_ok.stats().counters;
    assert_eq!((counters.retried, counters.requests, counters.failed), (2, 3, 0));
    let refusing = Mock::answering(400);
    let exporter_bad = exporter(&refusing.url(""), "", &environment);
    exporter_bad.log(log("a"));
    exporter_bad.log(log("b"));
    assert!(settled(&exporter_bad, |counters| counters.failed == 2));
    thread::sleep(Duration::from_millis(100));
    let stats = exporter_bad.stats();
    assert_eq!((stats.counters.retried, refusing.count()), (0, 1));
    assert!(stats.last_error.unwrap().starts_with("bad_request"));
}

#[test]
fn retries_are_bounded_and_a_rate_limit_answer_is_honoured() {
    let environment = Environment::default();
    let down = Mock::answering(500);
    let exporter_down = exporter(&down.url(""), "retries = 2", &environment);
    exporter_down.log(log("a"));
    assert!(settled(&exporter_down, |counters| counters.failed == 1));
    assert_eq!((exporter_down.stats().counters.retried, down.count()), (2, 3));
    let limited = Mock::start(|index, _, stream| {
        if index == 0 {
            respond(stream, 429, &[("Retry-After", "1")], b"slow down");
        } else {
            respond(stream, 200, &[], b"{}");
        }
    });
    let exporter_limited = exporter(&limited.url(""), "", &environment);
    let started = Instant::now();
    exporter_limited.log(log("a"));
    assert!(settled(&exporter_limited, |counters| counters.exported == 1));
    assert!(started.elapsed() >= Duration::from_millis(900), "{:?}", started.elapsed());
}

#[test]
fn a_redirect_is_refused_and_an_oversized_reply_is_a_failure() {
    let environment = Environment::default();
    let elsewhere = Mock::answering(200);
    let target = elsewhere.url("/stolen");
    let redirecting = Mock::start(move |_, _, stream| {
        respond(stream, 302, &[("Location", target.as_str())], b"moved");
    });
    let exporter_redirect = exporter(&redirecting.url(""), "", &environment);
    exporter_redirect.log(log("a"));
    assert!(settled(&exporter_redirect, |counters| counters.failed == 1));
    assert_eq!((redirecting.count(), elsewhere.count()), (1, 0));
    assert!(exporter_redirect.stats().last_error.unwrap().starts_with("invalid_response"));
    let large = Mock::start(|_, _, stream| respond(stream, 200, &[], &vec![b'x'; 200_000]));
    let exporter_large = exporter(&large.url(""), "", &environment);
    exporter_large.log(log("a"));
    assert!(settled(&exporter_large, |counters| counters.failed == 1));
    assert!(exporter_large.stats().last_error.unwrap().starts_with("response_too_large"));
    assert_eq!(large.count(), 1);
}

#[test]
fn a_silent_collector_ends_in_a_timeout() {
    let mock = Mock::start(|_, _, _| thread::sleep(Duration::from_secs(3)));
    let environment = Environment::default();
    let exporter = exporter(&mock.url(""), "timeout = \"1s\"\nretries = 0", &environment);
    exporter.log(log("a"));
    assert!(settled(&exporter, |counters| counters.failed == 1));
    assert!(exporter.stats().last_error.unwrap().starts_with("timeout"));
}

#[test]
fn a_partial_success_reply_is_counted_as_rejected() {
    let reply = r#"{"partialSuccess":{"rejectedLogRecords":"2","errorMessage":"too old password=hunter2"}}"#;
    let mock = Mock::start(move |_, _, stream| respond(stream, 200, &[], reply.as_bytes()));
    let environment = Environment::default();
    let exporter = exporter(&mock.url(""), "", &environment);
    for id in ["a", "b", "c"] {
        exporter.log(log(id));
    }
    assert!(settled(&exporter, |counters| counters.exported + counters.rejected == 3));
    let stats = exporter.stats();
    assert_eq!((stats.counters.exported, stats.counters.rejected), (1, 2));
    let error = stats.last_error.unwrap();
    assert!(error.starts_with("partial_success: too old") && !error.contains("hunter2"), "{error}");
}

#[test]
fn text_is_redacted_on_the_wire_and_a_token_never_shows_in_errors() {
    let mock = Mock::start(|_, seen, stream| {
        let echo = format!("refused {:?}", seen.headers);
        respond(stream, 400, &[], echo.as_bytes());
    });
    let environment = Environment::with(&[("OTLP_TOKEN", "tok-0123456789abcdef")]);
    let exporter = exporter(&mock.url(""), "token_ref = \"env:OTLP_TOKEN\"", &environment);
    let mut leaky = log("a");
    leaky.body = "deploy password=hunter2 key AKIAIOSFODNN7EXAMPLE".to_owned();
    leaky.attributes.push((
        "sysora.note".to_owned(),
        Value::Text("ghp_aB3dE6gH9jK2mN5pQ8sT1vW4yZ7cF0hJ2kL5".to_owned()),
    ));
    leaky.severity = Severity::Critical;
    exporter.log(leaky);
    assert!(settled(&exporter, |counters| counters.failed == 1));
    let wire = String::from_utf8(mock.requests()[0].body.clone()).unwrap();
    for secret in ["hunter2", "AKIAIOSFODNN7EXAMPLE", "ghp_aB3dE6gH9jK2mN5pQ8sT1vW4yZ7cF0hJ2kL5"] {
        assert!(!wire.contains(secret), "{wire}");
    }
    assert!(wire.contains("\"severityNumber\":17"));
    let error = exporter.stats().last_error.unwrap();
    assert!(!error.contains("tok-0123456789abcdef"), "{error}");
}

#[test]
fn a_dry_run_renders_and_counts_but_sends_nothing() {
    let mock = Mock::answering(200);
    let environment = Environment::default();
    let exporter = exporter(&mock.url(""), "dry_run = true", &environment);
    exporter.log(log("a"));
    exporter.metric(point("sysora.agent.up", 1));
    assert!(settled(&exporter, |counters| counters.rehearsed == 2));
    assert_eq!((mock.count(), exporter.stats().counters.exported), (0, 0));
}

#[test]
fn a_test_sends_one_record_and_reports_or_only_renders() {
    let mock = Mock::answering(200);
    let environment = Environment::default();
    let exporter = exporter(&mock.url(""), "", &environment);
    let sent = exporter.test(false);
    assert!(sent.delivered && !sent.dry_run, "{sent:?}");
    assert_eq!((sent.status, sent.error.as_deref()), (Some(200), None));
    assert!(sent.rendered.contains("sysora.test"));
    assert_eq!(mock.count(), 1);
    let dry = exporter.test(true);
    assert!(dry.dry_run && !dry.delivered && dry.status.is_none());
    assert_eq!(mock.count(), 1);
    let refusing = Mock::answering(500);
    let failing = self::exporter(&refusing.url(""), "", &environment);
    let report = failing.test(false);
    assert!(!report.delivered && report.error.unwrap().starts_with("unavailable"));
    assert_eq!(refusing.count(), 1);
}

#[test]
fn stop_interrupts_the_wait_between_retries() {
    let mock = Mock::answering(503);
    let environment = Environment::default();
    let exporter = exporter(&mock.url(""), "retries = 5\nretry_backoff = \"30s\"", &environment);
    exporter.log(log("a"));
    assert!(settled(&exporter, |counters| counters.retried == 1));
    let started = Instant::now();
    exporter.stop();
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
}

#[test]
fn a_secret_that_stops_resolving_fails_the_batch_without_sending() {
    let mock = Mock::answering(200);
    let environment = Environment::with(&[("OTLP_TOKEN", "tok-0123456789abcdef")]);
    let exporter = exporter(&mock.url(""), "token_ref = \"env:OTLP_TOKEN\"", &environment);
    environment.remove("OTLP_TOKEN");
    exporter.log(log("a"));
    assert!(settled(&exporter, |counters| counters.failed == 1));
    assert_eq!(mock.count(), 0);
    assert!(exporter.stats().last_error.unwrap().starts_with("credential"));
}
