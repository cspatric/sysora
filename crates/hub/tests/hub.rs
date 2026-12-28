#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use support::{Env, agent, finding, incident, plain_agent, wait_for};
use sysora_agent::Sink;
use sysora_hub::TenantId;
use sysora_observers::IncidentChange;
use sysora_transport::{EnrollmentToken, TransportError, enroll};
use sysora_uplink::{LinkState, SystemClock};

#[test]
fn a_host_enrolls_over_tls_delivers_records_and_appears_in_the_fleet_view() {
    let env = Env::new();
    let (identity, host_id) = env.enroll_host("acme", "node-1");
    let mut parts = plain_agent(&env, &identity, "node-1");
    parts
        .sink
        .publish(&[
            finding("boot-1", 1),
            incident("boot-1", 2, "memory-1000", IncidentChange::Opened),
            finding("boot-1", 3),
        ])
        .unwrap();
    wait_for("the records", || env.records("acme") == 3);
    let hosts = env.hosts("acme");
    assert_eq!(hosts.len(), 1);
    assert_eq!(hosts[0]["host_id"], host_id.as_str());
    assert_eq!(hosts[0]["connected"], true);
    assert_eq!(hosts[0]["open_incidents"], 1);
    assert_eq!(hosts[0]["credential"], "active");
    assert_eq!(hosts[0]["agent_version"], "0.1.0-test");
    assert_eq!(hosts[0]["resource"]["host.name"], "node-1");
    let incidents = env.incidents("acme");
    assert_eq!(incidents.len(), 1);
    assert_eq!(incidents[0]["id"], "memory-1000");
    assert_eq!(incidents[0]["state"], "open");
    parts.sink.publish(&[incident("boot-1", 4, "memory-1000", IncidentChange::Resolved)]).unwrap();
    wait_for("the resolution", || env.incidents("acme")[0]["state"] == "resolved");
    let status = env.get("/v1/status");
    assert_eq!(status["connected_hosts"], 1);
    parts.uplink.stop();
}

#[test]
fn a_resent_batch_is_deduplicated_by_host_boot_and_sequence() {
    let env = Env::new();
    let (identity, _) = env.enroll_host("acme", "node-1");
    let mut first = plain_agent(&env, &identity, "node-1");
    let batch: Vec<_> = (1..=5).map(|seq| finding("boot-1", seq)).collect();
    first.sink.publish(&batch).unwrap();
    wait_for("delivery", || env.records("acme") == 5);
    first.uplink.stop();
    let mut second = agent(
        &env,
        &identity,
        "node-1b",
        &env.hub.address().to_string(),
        Arc::new(SystemClock),
        "boot-1",
    );
    second.sink.publish(&batch).unwrap();
    wait_for("the second delivery", || {
        second.uplink.stats().records_acked + second.uplink.stats().duplicates == 5
    });
    assert_eq!(env.records("acme"), 5);
    assert_eq!(second.uplink.stats().duplicates, 5);
    second.uplink.stop();
}

#[test]
fn tenants_cannot_see_each_other_even_with_colliding_names_and_ids() {
    let env = Env::new();
    let (identity_a, _) = env.enroll_host("acme", "node-1");
    let (identity_b, _) = env.enroll_host("globex", "node-1");
    let mut a = plain_agent(&env, &identity_a, "node-1");
    let mut b = plain_agent(&env, &identity_b, "node-1");
    a.sink
        .publish(&[
            incident("boot-1", 1, "memory-1000", IncidentChange::Opened),
            finding("boot-1", 2),
        ])
        .unwrap();
    b.sink.publish(&[incident("boot-1", 1, "memory-1000", IncidentChange::Opened)]).unwrap();
    wait_for("both tenants", || env.records("acme") == 2 && env.records("globex") == 1);
    assert_eq!(env.incidents("acme").len(), 1);
    assert_eq!(env.incidents("globex").len(), 1);
    assert_eq!(env.hosts("acme").len(), 1);
    assert_eq!(env.hosts("globex").len(), 1);
    let host_a = env.hosts("acme")[0]["host_id"].as_str().unwrap().to_owned();
    let (status, _) = env.api("GET", &format!("/v1/cases?tenant=globex&host={host_a}&id=x"), None);
    assert_eq!(status, 404);
    let store = env.hub.store();
    let globex = TenantId::new("globex").unwrap();
    assert_eq!(store.incidents(&globex, false, Some(&host_a), 10).unwrap().len(), 0);
    let (status, _) = env.api("GET", "/v1/hosts", None);
    assert_eq!(status, 400);
    a.uplink.stop();
    b.uplink.stop();
}

#[test]
fn a_revoked_host_loses_its_live_session_and_cannot_reconnect() {
    let env = Env::new();
    let (identity, host_id) = env.enroll_host("acme", "node-1");
    let mut parts = plain_agent(&env, &identity, "node-1");
    parts.sink.publish(&[finding("boot-1", 1)]).unwrap();
    wait_for("the first record", || env.records("acme") == 1);
    assert!(parts.uplink.stats().connected());
    let (status, value) =
        env.api("POST", "/v1/revoke", Some(json!({"tenant": "acme", "host_id": host_id})));
    assert_eq!(status, 200, "{value}");
    wait_for("the link to drop", || !parts.uplink.stats().connected());
    parts.sink.publish(&[finding("boot-1", 2), finding("boot-1", 3)]).unwrap();
    wait_for("a refusal", || parts.uplink.stats().state == LinkState::Refused);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(env.records("acme"), 1);
    assert_eq!(env.hosts("acme")[0]["credential"], "revoked");
    assert!(parts.uplink.stats().spool.pending_records >= 2);
    parts.uplink.stop();
    let (status, _) =
        env.api("POST", "/v1/revoke", Some(json!({"tenant": "acme", "host_id": "nobody"})));
    assert_eq!(status, 404);
    let (status, _) =
        env.api("POST", "/v1/revoke", Some(json!({"tenant": "globex", "host_id": host_id})));
    assert_eq!(status, 404);
}

#[test]
fn a_revoked_credential_is_refused_at_the_handshake() {
    let env = Env::new();
    let (identity, host_id) = env.enroll_host("acme", "node-1");
    env.api("POST", "/v1/revoke", Some(json!({"tenant": "acme", "host_id": host_id})));
    let mut parts = plain_agent(&env, &identity, "node-1");
    parts.sink.publish(&[finding("boot-1", 1)]).unwrap();
    wait_for("a refusal", || parts.uplink.stats().state == LinkState::Refused);
    assert_eq!(env.records("acme"), 0);
    parts.uplink.stop();
}

#[test]
fn an_enrollment_token_works_once_and_a_wrong_token_fails() {
    let env = Env::new();
    let token = env.token("acme", "node-1");
    let parsed = EnrollmentToken::parse(&token).unwrap();
    let settings = env.client_settings(&env.hub.address().to_string());
    assert!(enroll(&settings, &parsed, "0.1", "node-1").is_ok());
    let again = enroll(&settings, &parsed, "0.1", "node-1").unwrap_err();
    assert!(matches!(again, TransportError::Peer(_)), "{again}");
    let forged = EnrollmentToken::generate(env.hub.pin()).unwrap();
    assert!(enroll(&settings, &forged, "0.1", "node-1").is_err());
    assert_eq!(env.hosts("acme").len(), 1);
}

#[test]
fn repeated_failed_enrollments_from_one_address_are_rate_limited() {
    let env = Env::new();
    let settings = env.client_settings(&env.hub.address().to_string());
    let mut limited = false;
    for _ in 0..8 {
        let forged = EnrollmentToken::generate(env.hub.pin()).unwrap();
        if let Err(TransportError::Peer(frame)) = enroll(&settings, &forged, "0.1", "x") {
            limited |= frame.code == sysora_protocol::ErrorCode::RateLimited;
        }
    }
    assert!(limited);
    let valid = EnrollmentToken::parse(&env.token("acme", "node-1")).unwrap();
    assert!(enroll(&settings, &valid, "0.1", "node-1").is_err());
}

#[test]
fn an_expired_token_is_refused() {
    let env = Env::with(|settings| settings.token_ttl = Duration::from_millis(50));
    let token = EnrollmentToken::parse(&env.token("acme", "node-1")).unwrap();
    std::thread::sleep(Duration::from_millis(120));
    assert!(
        enroll(&env.client_settings(&env.hub.address().to_string()), &token, "0.1", "n").is_err()
    );
}

#[test]
fn a_tenant_over_its_storage_quota_has_records_rejected() {
    let env = Env::with(|settings| settings.max_tenant_mb = 1);
    let (identity, _) = env.enroll_host("acme", "node-1");
    let parts = plain_agent(&env, &identity, "node-1");
    let big = |seq: u64| {
        let mut record = finding("boot-1", seq);
        if let sysora_agent::Record::Finding { finding, .. } = &mut record {
            finding.summary = "x".repeat(30_000);
        }
        record
    };
    parts.uplink.stop();
    let mut parts = agent_without_redaction(&env, &identity);
    for seq in 1..=60 {
        parts.sink.publish(&[big(seq)]).unwrap();
    }
    wait_for("quota rejections", || parts.uplink.stats().rejected_records > 0);
    assert!(env.hub.store().tenant_bytes(&TenantId::new("acme").unwrap()).unwrap() <= 1024 * 1024);
    parts.uplink.stop();
}

fn agent_without_redaction(env: &Env, identity: &std::path::Path) -> sysora_uplink::Parts {
    let config = sysora_agent::HubConfig {
        enabled: true,
        address: env.hub.address().to_string(),
        server_name: "localhost".to_owned(),
        identity: identity.to_path_buf(),
        spool_dir: env.dir.path().join("spool-raw"),
        ..sysora_agent::HubConfig::default()
    };
    let mut settings = sysora_uplink::UplinkSettings::from_config(&config, "0.1.0-test");
    settings.io_timeout = Duration::from_secs(3);
    let dialer = sysora_uplink::TlsDialer::new(
        &config.address,
        "localhost",
        Duration::from_secs(2),
        Duration::from_secs(3),
        settings.ceiling,
    );
    let parts = sysora_uplink::start(
        settings,
        Box::new(dialer),
        Arc::new(SystemClock),
        Box::new(sysora_uplink::Passthrough),
    )
    .unwrap();
    parts.uplink.describe("boot-1", &std::collections::BTreeMap::new());
    parts
}

#[test]
fn the_hub_keeps_its_pin_and_credentials_across_a_restart() {
    let env = Env::new();
    let pin = env.hub.pin();
    let (identity, _) = env.enroll_host("acme", "node-1");
    let mut parts = plain_agent(&env, &identity, "node-1");
    parts.sink.publish(&[finding("boot-1", 1)]).unwrap();
    wait_for("delivery", || env.records("acme") == 1);
    let dir = env.dir.path().to_path_buf();
    let env = env.restart();
    assert_eq!(env.hub.pin(), pin);
    assert_eq!(env.records("acme"), 1);
    assert_eq!(dir, env.dir.path());
    parts.uplink.stop();
    let mut again = agent(
        &env,
        &identity,
        "node-1",
        &env.hub.address().to_string(),
        Arc::new(SystemClock),
        "boot-1",
    );
    again.sink.publish(&[finding("boot-1", 2)]).unwrap();
    wait_for("delivery after the restart", || env.records("acme") == 2);
    again.uplink.stop();
}

#[test]
fn an_agent_restart_with_a_new_boot_marks_open_incidents_unresolved_at_restart() {
    let env = Env::new();
    let (identity, _) = env.enroll_host("acme", "node-1");
    let mut first = plain_agent(&env, &identity, "node-1");
    first.sink.publish(&[incident("boot-1", 1, "memory-1000", IncidentChange::Opened)]).unwrap();
    wait_for("the incident", || env.incidents("acme").len() == 1);
    first.uplink.stop();
    let mut second = agent(
        &env,
        &identity,
        "node-1",
        &env.hub.address().to_string(),
        Arc::new(SystemClock),
        "boot-2",
    );
    second.sink.publish(&[finding("boot-2", 1)]).unwrap();
    wait_for("the new boot", || env.hosts("acme")[0]["boot_id"] == "boot-2");
    assert_eq!(env.incidents("acme")[0]["state"], "unresolved_at_restart");
    second.uplink.stop();
}

#[test]
fn a_skewed_host_clock_is_reported_and_does_not_affect_acceptance() {
    let env = Env::new();
    let (identity, _) = env.enroll_host("acme", "node-1");
    let clock = Arc::new(sysora_uplink::OffsetClock::new(-3_600_000));
    let mut parts =
        agent(&env, &identity, "node-1", &env.hub.address().to_string(), clock, "boot-1");
    parts.sink.publish(&[finding("boot-1", 1)]).unwrap();
    wait_for("delivery", || env.records("acme") == 1);
    let skew = env.hosts("acme")[0]["clock_skew_ms"].as_i64().unwrap();
    assert!((-3_700_000..=-3_500_000).contains(&skew), "{skew}");
    parts.uplink.stop();
}

#[test]
fn a_credential_near_its_end_is_renewed_and_the_new_one_works() {
    let env = Env::with(|settings| settings.credential_lifetime = Duration::from_secs(6));
    let (identity, host_id) = env.enroll_host("acme", "node-1");
    let before = sysora_transport::Identity::load(&identity).unwrap().unwrap().fingerprint();
    std::thread::sleep(Duration::from_millis(4200));
    let mut parts = plain_agent(&env, &identity, "node-1");
    parts.sink.publish(&[finding("boot-1", 1)]).unwrap();
    wait_for("delivery", || env.records("acme") == 1);
    wait_for("renewal", || parts.uplink.stats().renewals == 1);
    let after = sysora_transport::Identity::load(&identity).unwrap().unwrap();
    assert_ne!(after.fingerprint(), before);
    assert_eq!(after.info().host_id, host_id);
    parts.uplink.stop();
    let mut again = plain_agent(&env, &identity, "node-1");
    again.sink.publish(&[finding("boot-1", 2)]).unwrap();
    wait_for("delivery with the renewed credential", || env.records("acme") == 2);
    again.uplink.stop();
}

#[test]
fn the_api_rejects_garbage() {
    let env = Env::new();
    for target in ["/nope", "/v1/hosts?tenant=bad%20tenant", "/v1/incidents?tenant="] {
        let (status, _) = env.api("GET", target, None);
        assert!(status == 400 || status == 404, "{target} {status}");
    }
    let (status, _) = env.api("POST", "/v1/enroll", Some(json!({"tenant": 5})));
    assert_eq!(status, 400);
    let (status, _) = env.api("POST", "/v1/enroll", None);
    assert_eq!(status, 400);
}
