#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use support::{
    Environment, Mock, channel, event, hidden, notifier, respond, settled, stats, wait_until,
};
use sysora_notify::{Level, NotifyError, Outcome};

const ROUTING: &str = "R0UT1NGKEY0123456789abcdef0123456";

fn outcomes(notifier: &sysora_notify::Notifier, event: &sysora_notify::Event) -> Vec<Outcome> {
    notifier.offer(event).into_iter().map(|offered| offered.outcome).collect()
}

#[test]
fn an_incident_notifies_once_per_transition() {
    let mock = Mock::answering(200);
    let environment = Environment::default();
    let notifier = notifier(&channel("c1", "webhook", &mock.url("/hook"), ""), &environment);
    let steps = [
        (event("inc-1", Level::Warning, false, 1_000), Outcome::Queued),
        (event("inc-1", Level::Warning, false, 1_000), Outcome::Deduplicated),
        (event("inc-1", Level::Warning, false, 2_000), Outcome::Deduplicated),
        (event("inc-1", Level::Critical, false, 3_000), Outcome::Queued),
        (event("inc-1", Level::Warning, false, 4_000), Outcome::Deduplicated),
        (event("inc-1", Level::Critical, true, 5_000), Outcome::Queued),
        (event("inc-1", Level::Critical, true, 5_000), Outcome::Deduplicated),
        (event("inc-1", Level::Critical, false, 3_500), Outcome::Deduplicated),
    ];
    for (event, expected) in &steps {
        assert_eq!(outcomes(&notifier, event), [*expected], "{event:?}");
    }
    assert!(settled(&notifier, "c1", |counters| counters.sent == 3));
    let kinds: Vec<String> = mock
        .requests()
        .iter()
        .map(|seen| seen.json()["event"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(kinds, ["opened", "escalated", "resolved"]);
    let counters = stats(&notifier, "c1").counters;
    assert_eq!((counters.queued, counters.deduplicated), (3, 5));
}

#[test]
fn a_reopened_incident_is_announced_again() {
    let mock = Mock::answering(200);
    let environment = Environment::default();
    let notifier = notifier(&channel("c1", "webhook", &mock.url("/hook"), ""), &environment);
    for (incident, resolved, at) in [("a", false, 1_000), ("a", true, 2_000), ("a", false, 3_000)] {
        assert_eq!(
            outcomes(&notifier, &event(incident, Level::Warning, resolved, at)),
            [Outcome::Queued]
        );
    }
    assert!(settled(&notifier, "c1", |counters| counters.sent == 3));
}

#[test]
fn severity_and_tenant_filters_apply_before_anything_else() {
    let mock = Mock::answering(200);
    let environment = Environment::default();
    let extra = "min_severity = \"critical\"\ntenants = [\"acme\"]";
    let notifier = notifier(&channel("c1", "webhook", &mock.url("/hook"), extra), &environment);
    let info = event("a", Level::Info, false, 1_000);
    let warning = event("b", Level::Warning, false, 1_000);
    let mut stranger = event("c", Level::Critical, false, 1_000);
    stranger.tenant = "globex".to_owned();
    for filtered in [&info, &warning, &stranger] {
        assert_eq!(outcomes(&notifier, filtered), [Outcome::Filtered]);
    }
    assert_eq!(outcomes(&notifier, &event("d", Level::Critical, false, 1_000)), [Outcome::Queued]);
    assert!(settled(&notifier, "c1", |counters| counters.sent == 1));
    let counters = stats(&notifier, "c1").counters;
    assert_eq!((counters.filtered, counters.queued, counters.deduplicated), (3, 1, 0));
    assert_eq!(mock.count(), 1);
}

#[test]
fn channels_filter_independently() {
    let mock = Mock::answering(200);
    let environment = Environment::default();
    let text = format!(
        "{}{}",
        channel("loud", "webhook", &mock.url("/loud"), "min_severity = \"info\""),
        channel("quiet", "webhook", &mock.url("/quiet"), "min_severity = \"critical\""),
    );
    let notifier = notifier(&text, &environment);
    let offered = notifier.offer(&event("a", Level::Warning, false, 1_000));
    let by_name: Vec<(&str, Outcome)> =
        offered.iter().map(|item| (item.channel.as_str(), item.outcome)).collect();
    assert_eq!(by_name, [("loud", Outcome::Queued), ("quiet", Outcome::Filtered)]);
    assert!(settled(&notifier, "loud", |counters| counters.sent == 1));
    assert_eq!(mock.requests()[0].path, "/loud");
}

#[test]
fn the_rate_limit_caps_admissions_and_the_rest_wait_for_a_later_update() {
    let mock = Mock::answering(200);
    let environment = Environment::default();
    let text = channel("c1", "webhook", &mock.url("/hook"), "rate_per_minute = 2");
    let notifier = notifier(&text, &environment);
    let verdicts: Vec<Outcome> = (1..=4)
        .map(|index| {
            outcomes(&notifier, &event(&format!("inc-{index}"), Level::Critical, false, 1_000))[0]
        })
        .collect();
    assert_eq!(
        verdicts,
        [Outcome::Queued, Outcome::Queued, Outcome::RateLimited, Outcome::RateLimited]
    );
    assert!(settled(&notifier, "c1", |counters| counters.sent == 2));
    let counters = stats(&notifier, "c1").counters;
    assert_eq!((counters.rate_limited, counters.queued), (2, 2));
    assert_eq!(
        outcomes(&notifier, &event("inc-3", Level::Critical, false, 2_000)),
        [Outcome::RateLimited]
    );
    assert_eq!(mock.count(), 2);
}

#[test]
fn a_full_queue_refuses_new_events_and_counts_them() {
    let (release, gate) = mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let mock = Mock::start(move |index, _, stream| {
        if index == 0 {
            let _ = gate.lock().unwrap().recv_timeout(Duration::from_secs(20));
        }
        respond(stream, 200, &[], b"ok");
    });
    let environment = Environment::default();
    let text = format!("queue = 1\n{}", channel("c1", "webhook", &mock.url("/hook"), ""));
    let notifier = notifier(&text, &environment);
    assert_eq!(outcomes(&notifier, &event("a", Level::Critical, false, 1)), [Outcome::Queued]);
    assert!(mock.wait_for(1));
    assert!(wait_until(Duration::from_secs(5), || stats(&notifier, "c1").queue_depth == 0));
    assert_eq!(outcomes(&notifier, &event("b", Level::Critical, false, 1)), [Outcome::Queued]);
    assert_eq!(outcomes(&notifier, &event("c", Level::Critical, false, 1)), [Outcome::Dropped]);
    let snapshot = stats(&notifier, "c1");
    assert_eq!((snapshot.queue_depth, snapshot.counters.dropped), (1, 1));
    release.send(()).unwrap();
    assert!(settled(&notifier, "c1", |counters| counters.sent == 2));
    assert_eq!(outcomes(&notifier, &event("c", Level::Critical, false, 1)), [Outcome::Queued]);
    assert!(settled(&notifier, "c1", |counters| counters.sent == 3));
}

#[test]
fn counters_account_for_every_offered_event_under_concurrency() {
    let mock = Mock::answering(200);
    let environment = Environment::default();
    let text = format!(
        "queue = 10000\n{}",
        channel("c1", "webhook", &mock.url("/hook"), "rate_per_minute = 600")
    );
    let notifier = Arc::new(notifier(&text, &environment));
    let threads: Vec<_> = (0..8)
        .map(|worker| {
            let notifier = Arc::clone(&notifier);
            thread::spawn(move || {
                for index in 0..100 {
                    let id = format!("inc-{worker}-{index}");
                    notifier.offer(&event(&id, Level::Critical, false, 1_000));
                }
            })
        })
        .collect();
    for handle in threads {
        handle.join().unwrap();
    }
    let counters = stats(&notifier, "c1").counters;
    assert_eq!(counters.queued + counters.rate_limited + counters.dropped, 800);
    assert_eq!(counters.queued, 600);
    assert!(settled(&notifier, "c1", |counters| counters.sent == 600));
    assert_eq!(mock.count(), 600);
}

#[test]
fn a_dry_run_channel_renders_and_counts_but_sends_nothing() {
    let mock = Mock::answering(200);
    let environment = Environment::default();
    let notifier =
        notifier(&channel("c1", "webhook", &mock.url("/hook"), "dry_run = true"), &environment);
    notifier.offer(&event("inc-1", Level::Critical, false, 1_000));
    assert!(settled(&notifier, "c1", |counters| counters.rehearsed == 1));
    thread::sleep(Duration::from_millis(100));
    let snapshot = stats(&notifier, "c1");
    assert_eq!((snapshot.counters.sent, snapshot.counters.failed), (0, 0));
    assert!(snapshot.dry_run);
    assert!(snapshot.last_rehearsal.unwrap().contains("\"schema\":\"sysora.notification/1\""));
    assert_eq!(mock.count(), 0);
}

#[test]
fn secrets_in_a_summary_are_redacted_before_the_request_leaves() {
    let mock = Mock::answering(200);
    let environment = Environment::default();
    let notifier = notifier(&channel("c1", "webhook", &mock.url("/hook"), ""), &environment);
    let mut leaky = event("inc-1", Level::Critical, false, 1_000);
    leaky.summary = "deploy password=hunter2 key AKIAIOSFODNN7EXAMPLE failed".to_owned();
    leaky.host_name = "db-1 token=ghp_aB3dE6gH9jK2mN5pQ8sT1vW4yZ7cF0hJ2kL5".to_owned();
    notifier.offer(&leaky);
    assert!(settled(&notifier, "c1", |counters| counters.sent == 1));
    let text = String::from_utf8(mock.requests()[0].body.clone()).unwrap();
    for secret in ["hunter2", "AKIAIOSFODNN7EXAMPLE", "ghp_aB3dE6gH9jK2mN5pQ8sT1vW4yZ7cF0hJ2kL5"] {
        assert!(!text.contains(secret), "{text}");
    }
    assert!(text.contains("deploy") && text.contains("failed"), "{text}");
}

#[test]
fn a_test_sends_once_and_skips_the_queue_the_dedup_table_and_the_rate_limit() {
    let mock = Mock::answering(200);
    let environment = Environment::default();
    let text = channel("c1", "webhook", &mock.url("/hook"), "rate_per_minute = 1");
    let notifier = notifier(&text, &environment);
    for _ in 0..3 {
        let report = notifier.test("c1", false).unwrap();
        assert!(report.delivered && !report.dry_run, "{report:?}");
        assert_eq!((report.status, report.error.as_deref()), (Some(200), None));
        assert!(report.rendered.contains("\"event\":\"test\""), "{}", report.rendered);
    }
    assert_eq!(mock.count(), 3);
    let counters = stats(&notifier, "c1").counters;
    assert_eq!((counters.queued, counters.sent, counters.rate_limited), (0, 0, 0));
}

#[test]
fn a_dry_run_test_renders_and_sends_nothing() {
    let mock = Mock::answering(200);
    let hook = mock.url("/services/hook");
    let environment = Environment::with(&[("HOOK", &hook)]);
    let notifier = notifier(&hidden("c1", "slack", "url_ref = \"env:HOOK\""), &environment);
    let report = notifier.test("c1", true).unwrap();
    assert!(report.dry_run && !report.delivered);
    assert_eq!((report.status, report.error), (None, None));
    assert!(report.rendered.contains("Test notification"), "{}", report.rendered);
    assert_eq!(mock.count(), 0);
}

#[test]
fn a_failing_test_reports_the_error_after_one_attempt() {
    let mock = Mock::answering(500);
    let environment = Environment::default();
    let notifier = notifier(&channel("c1", "webhook", &mock.url("/hook"), ""), &environment);
    let report = notifier.test("c1", false).unwrap();
    assert!(!report.delivered);
    assert!(report.error.unwrap().starts_with("unavailable"));
    assert_eq!(mock.count(), 1);
}

#[test]
fn an_unknown_channel_is_an_error() {
    let notifier = notifier("", &Environment::default());
    assert!(
        matches!(notifier.test("nope", false), Err(NotifyError::UnknownChannel(name)) if name == "nope")
    );
}

#[test]
fn a_pagerduty_test_triggers_and_resolves_the_same_key_and_masks_the_routing_key() {
    let mock = Mock::answering(202);
    let environment = Environment::with(&[("ROUTING", ROUTING)]);
    let text =
        channel("pd", "pagerduty", &mock.url("/v2/enqueue"), "routing_key_ref = \"env:ROUTING\"");
    let notifier = notifier(&text, &environment);
    let report = notifier.test("pd", false).unwrap();
    assert!(report.delivered, "{report:?}");
    assert_eq!(report.status, Some(202));
    assert!(!report.rendered.contains("R0UT1NGKEY") && report.rendered.contains("<redacted>"));
    let sent = mock.requests();
    assert_eq!(sent.len(), 2);
    let (trigger, resolve) = (sent[0].json(), sent[1].json());
    assert_eq!(
        (trigger["event_action"].as_str(), resolve["event_action"].as_str()),
        (Some("trigger"), Some("resolve"))
    );
    assert_eq!(trigger["dedup_key"], resolve["dedup_key"]);
    assert_eq!(
        (trigger["routing_key"].as_str(), resolve["routing_key"].as_str()),
        (Some(ROUTING), Some(ROUTING))
    );
    assert!(trigger["dedup_key"].as_str().unwrap().starts_with("sysora/test/sysora-test/test-"));
}

#[test]
fn stop_interrupts_the_wait_between_retries() {
    let mock = Mock::answering(503);
    let environment = Environment::default();
    let text = channel("c1", "webhook", &mock.url("/hook"), "retries = 5\nretry_backoff = \"30s\"");
    let notifier = notifier(&text, &environment);
    notifier.offer(&event("inc-1", Level::Critical, false, 1_000));
    assert!(settled(&notifier, "c1", |counters| counters.retried == 1));
    let started = Instant::now();
    notifier.stop();
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    assert_eq!(mock.count(), 1);
}

#[test]
fn stop_gives_up_on_a_request_that_never_answers_after_a_bounded_wait() {
    let mock = Mock::start(|_, _, _| thread::sleep(Duration::from_secs(12)));
    let environment = Environment::default();
    let text = channel("c1", "webhook", &mock.url("/hook"), "timeout = \"30s\"");
    let notifier = notifier(&text, &environment);
    notifier.offer(&event("inc-1", Level::Critical, false, 1_000));
    assert!(mock.wait_for(1));
    let started = Instant::now();
    notifier.stop();
    let waited = started.elapsed();
    assert!(waited >= Duration::from_secs(2) && waited < Duration::from_secs(6), "{waited:?}");
}
