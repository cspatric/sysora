#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::time::Duration;

use support::{Env, case, due, finding, producer, report, wait_for};
use sysora_agent::{Outbound, Sink};
use sysora_hub::TenantId;
use sysora_telemetry::Timestamp;
use sysora_transport::proxy::FaultProxy;

fn at(millis: u64) -> Timestamp {
    Timestamp::from_unix_millis(1_700_000_000_000 + millis)
}

fn host_row(env: &Env) -> serde_json::Value {
    env.hosts("acme")[0].clone()
}

fn status_of(env: &Env, host: &str) -> (u16, serde_json::Value) {
    env.api("GET", &format!("/v1/hosts/status?tenant=acme&host={host}"), None)
}

fn case_of(env: &Env, host: &str, id: &str) -> (u16, serde_json::Value) {
    env.api("GET", &format!("/v1/cases?tenant=acme&host={host}&id={id}"), None)
}

#[test]
fn the_hub_shows_the_last_status_of_a_host_and_a_summary_in_the_fleet_view() {
    let env = Env::new();
    let (identity, host) = env.enroll_host("acme", "node-1");
    let mut parts = producer(&env, &identity, &env.hub.address().to_string(), "boot-1", "node-1");
    wait_for("the link", || parts.uplink.stats().connected());
    assert!(due(&mut parts));
    parts.outbound.status(&report(1), at(1_000));
    wait_for("the first status", || host_row(&env)["status"]["ticks"] == 1);
    let row = host_row(&env);
    assert_eq!(row["status"]["running"], true);
    assert_eq!(row["status"]["level"], "normal");
    assert_eq!(row["status"]["open_incidents"], 0);
    assert!(row["status"]["version"].as_str().is_some_and(|version| !version.is_empty()));
    assert_eq!(row["status_at_ms"], 1_700_000_001_000_u64);
    let (code, full) = status_of(&env, &host);
    assert_eq!(code, 200, "{full}");
    assert_eq!(full["seq"], 1);
    assert_eq!(full["boot_id"], "boot-1");
    assert_eq!(full["status"]["ticks"], 1);
    assert!(full["status"]["collectors"].is_array());
    assert!(full["status"]["omitted"].is_null());
    assert!(serde_json::to_vec(&full["status"]).unwrap().len() < 64 * 1024);
    wait_for("the second period", || due(&mut parts));
    parts.outbound.status(&report(3), at(2_000));
    wait_for("the newer status", || host_row(&env)["status"]["ticks"] == 3);
    let (_, full) = status_of(&env, &host);
    assert_eq!(full["seq"], 2);
    assert_eq!(parts.uplink.stats().status_records, 2);
    parts.uplink.stop();
}

#[test]
fn a_host_that_never_sent_a_status_has_none_and_other_tenants_cannot_read_it() {
    let env = Env::new();
    let (_, host) = env.enroll_host("acme", "node-1");
    assert_eq!(host_row(&env)["status"], serde_json::Value::Null);
    assert_eq!(host_row(&env)["status_at_ms"], serde_json::Value::Null);
    assert_eq!(status_of(&env, &host).0, 404);
    let (other, _) = env.enroll_host("globex", "node-1");
    let mut parts = producer(&env, &other, &env.hub.address().to_string(), "boot-1", "node-2");
    wait_for("the link", || parts.uplink.stats().connected());
    assert!(due(&mut parts));
    parts.outbound.status(&report(1), at(1_000));
    wait_for("globex status", || env.hosts("globex")[0]["status"]["ticks"] == 1);
    assert_eq!(status_of(&env, &host).0, 404);
    let globex_host = env.hosts("globex")[0]["host_id"].as_str().unwrap().to_owned();
    let (code, _) =
        env.api("GET", &format!("/v1/hosts/status?tenant=acme&host={globex_host}"), None);
    assert_eq!(code, 404);
    parts.uplink.stop();
}

#[test]
fn a_status_with_an_old_sequence_is_a_duplicate_and_never_replaces_a_newer_one() {
    let env = Env::new();
    let (identity, host) = env.enroll_host("acme", "node-1");
    let mut first = producer(&env, &identity, &env.hub.address().to_string(), "boot-1", "first");
    wait_for("the link", || first.uplink.stats().connected());
    assert!(due(&mut first));
    first.outbound.status(&report(1), at(1_000));
    wait_for("seq 1", || host_row(&env)["status"]["ticks"] == 1);
    wait_for("the next period", || due(&mut first));
    first.outbound.status(&report(2), at(2_000));
    wait_for("seq 2", || host_row(&env)["status"]["ticks"] == 2);
    first.uplink.stop();
    let mut replay = producer(&env, &identity, &env.hub.address().to_string(), "boot-1", "replay");
    wait_for("the link again", || replay.uplink.stats().connected());
    assert!(due(&mut replay));
    replay.outbound.status(&report(1), at(1_000));
    wait_for("the duplicate verdict", || replay.uplink.stats().duplicates == 1);
    assert_eq!(host_row(&env)["status"]["ticks"], 2);
    assert_eq!(status_of(&env, &host).1["seq"], 2);
    replay.uplink.stop();
    let mut reboot = producer(&env, &identity, &env.hub.address().to_string(), "boot-2", "reboot");
    wait_for("the link after a reboot", || reboot.uplink.stats().connected());
    assert!(due(&mut reboot));
    reboot.outbound.status(&report(1), at(9_000));
    wait_for("the new boot", || status_of(&env, &host).1["boot_id"] == "boot-2");
    assert_eq!(status_of(&env, &host).1["seq"], 1);
    reboot.uplink.stop();
}

#[test]
fn a_case_file_reaches_the_hub_and_an_identical_resend_is_a_duplicate() {
    let env = Env::new();
    let (identity, host) = env.enroll_host("acme", "node-1");
    let mut parts = producer(&env, &identity, &env.hub.address().to_string(), "boot-1", "a");
    parts.outbound.case_file(&case("memory-1000", 0.6, 0), at(7_000));
    wait_for("the case file", || case_of(&env, &host, "memory-1000").0 == 200);
    let (_, body) = case_of(&env, &host, "memory-1000");
    assert_eq!(body["content_type"], "application/json");
    assert_eq!(body["content"]["id"], "memory-1000");
    assert!((body["content"]["leading_belief"].as_f64().unwrap() - 0.6).abs() < 1e-9);
    assert_eq!(parts.uplink.stats().case_records, 1);
    parts.uplink.stop();
    let mut again = producer(&env, &identity, &env.hub.address().to_string(), "boot-1", "b");
    again.outbound.case_file(&case("memory-1000", 0.6, 0), at(7_000));
    wait_for("the duplicate", || again.uplink.stats().duplicates == 1);
    let store = env.hub.store();
    let bytes = store.case_file_bytes(&TenantId::new("acme").unwrap()).unwrap();
    assert!(bytes > 0);
    again.outbound.case_file(&case("memory-1000", 0.9, 0), at(8_000));
    wait_for("the newer case", || {
        let (_, body) = case_of(&env, &host, "memory-1000");
        (body["content"]["leading_belief"].as_f64().unwrap_or(0.0) - 0.9).abs() < 1e-9
    });
    assert_eq!(store.case_file_bytes(&TenantId::new("acme").unwrap()).unwrap(), bytes);
    again.uplink.stop();
}

#[test]
fn a_hub_outage_loses_nothing_that_fits_in_the_spool_and_skips_stale_status_snapshots() {
    let env = Env::new();
    let (identity, host) = env.enroll_host("acme", "node-1");
    let proxy = FaultProxy::start(env.hub.address()).unwrap();
    let mut parts = producer(&env, &identity, &proxy.address().to_string(), "boot-1", "outage");
    wait_for("the link", || parts.uplink.stats().connected());
    assert!(due(&mut parts));
    parts.outbound.status(&report(1), at(1_000));
    wait_for("the first status", || host_row(&env)["status"]["ticks"] == 1);
    wait_for("its acknowledgement", || {
        let stats = parts.uplink.stats();
        stats.records_acked == 1 && stats.spool.pending_records == 0
    });
    proxy.set_partitioned(true);
    proxy.drop_connections();
    let findings: Vec<_> = (1..=20).map(|seq| finding("boot-1", seq)).collect();
    parts.sink.publish(&findings).unwrap();
    for index in 0..3 {
        parts.outbound.case_file(&case(&format!("memory-{index}"), 0.5, 0), at(3_000 + index));
    }
    wait_for("the link to drop", || !parts.uplink.stats().connected());
    wait_for("spooling", || parts.uplink.stats().spool.pending_records == 23);
    std::thread::sleep(Duration::from_millis(150));
    assert!(!due(&mut parts));
    assert!(parts.uplink.stats().status_skipped > 0);
    assert_eq!(parts.uplink.stats().status_records, 1);
    proxy.set_partitioned(false);
    wait_for("the findings", || env.records("acme") == 20);
    wait_for("the cases", || {
        (0..3).all(|index| case_of(&env, &host, &format!("memory-{index}")).0 == 200)
    });
    wait_for("the spool to drain", || parts.uplink.stats().spool.pending_records == 0);
    assert_eq!(parts.uplink.stats().dropped_records(), 0);
    wait_for("a fresh status", || due(&mut parts));
    parts.outbound.status(&report(5), at(9_000));
    wait_for("the status after the outage", || host_row(&env)["status"]["ticks"] == 5);
    parts.uplink.stop();
}

#[test]
fn case_files_count_against_the_tenant_quota() {
    let env = Env::with(|settings| settings.max_tenant_mb = 1);
    let (identity, host) = env.enroll_host("acme", "node-1");
    let mut parts = producer(&env, &identity, &env.hub.address().to_string(), "boot-1", "quota");
    for index in 0..30_u64 {
        parts.outbound.case_file(&case(&format!("case-{index}"), 0.5, 50_000), at(index));
    }
    wait_for("the verdicts", || {
        let stats = parts.uplink.stats();
        stats.records_acked + stats.rejected_records >= 30
    });
    let stats = parts.uplink.stats();
    assert!(stats.rejected_records > 0, "{stats:?}");
    assert!(stats.records_acked > 0, "{stats:?}");
    let bytes = env.hub.store().case_file_bytes(&TenantId::new("acme").unwrap()).unwrap();
    assert!(bytes <= 1024 * 1024, "{bytes}");
    assert_eq!(case_of(&env, &host, "case-0").0, 200);
    assert_eq!(case_of(&env, &host, "case-29").0, 404);
    parts.uplink.stop();
}
