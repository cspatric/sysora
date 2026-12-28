#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use serde_json::json;
use support::{fleet, incident, member, wait_for};
use sysora_agent::Sink;
use sysora_observers::IncidentChange;
use sysora_sdk::{
    Client, FollowStart, IncidentQuery, IncidentState, Limits, MIN_FOLLOW_INTERVAL, SdkError,
};

fn limits(page_size: u32) -> Limits {
    Limits { page_size, follow_interval: MIN_FOLLOW_INTERVAL, ..Limits::default() }
}

#[test]
fn a_client_of_the_local_socket_reads_what_the_hub_holds() {
    let fleet = fleet(3);
    let client = Client::unix(fleet.env.socket(), "acme").unwrap();

    let status = client.status().unwrap();
    assert_eq!(status.connected_hosts, 3);
    assert_eq!(status.tenants, Some(1));
    assert!(status.pin.is_some() && status.tenant.is_none());
    assert_eq!(client.tenants().unwrap(), ["acme"]);

    let hosts = client.hosts().unwrap();
    assert!(!hosts.truncated);
    assert_eq!(hosts.items.len(), 3);
    let mut expected = fleet.hosts.clone();
    expected.sort();
    let ids: Vec<&str> = hosts.items.iter().map(|host| host.host_id.as_str()).collect();
    assert_eq!(ids, expected);
    for host in &hosts.items {
        assert!(host.connected && host.has_reported());
        assert_eq!(host.credential, "active");
        assert_eq!(host.agent_version, "0.1.0-test");
        assert_eq!(host.status.as_ref().unwrap().ticks, Some(1));
        assert_eq!(host.open_incidents, 1);
        assert!(host.resource.contains_key("host.name"));
    }
    let one = client.host(&fleet.hosts[1]).unwrap().unwrap();
    assert_eq!(one.host_id, fleet.hosts[1]);
    assert!(client.host("h-missing").unwrap().is_none());

    let status = client.host_status(&fleet.hosts[0]).unwrap().unwrap();
    assert_eq!(status.status["running"], true);
    assert!(status.status["collectors"].is_array());
    assert!(status.at_ms > 0 && status.seq >= 1);
    assert!(client.host_status("h-missing").unwrap().is_none());

    let all = client.incidents(&IncidentQuery::default()).unwrap();
    assert_eq!(all.items.len(), 6);
    let open = client.incidents(&IncidentQuery { open_only: true, host: None }).unwrap();
    assert_eq!(open.items.len(), 3);
    assert!(open.items.iter().all(|incident| incident.state == IncidentState::Open));
    let of_host = client
        .incidents(&IncidentQuery { open_only: false, host: Some(fleet.hosts[2].clone()) })
        .unwrap();
    assert_eq!(of_host.items.len(), 2);
    assert!(of_host.items.iter().all(|incident| incident.host_id == fleet.hosts[2]));

    let target = &open.items[0];
    let index: usize = target.id.trim_start_matches("memory-").parse().unwrap();
    let detail = client.incident(&target.host_id, &target.id).unwrap().unwrap();
    assert_eq!(detail.id, target.id);
    let record = detail.record.unwrap();
    assert_eq!(record.change, "opened");
    assert_eq!(record.incident.members.len(), 2);
    assert!(record.incident.members.iter().any(|member| member.finding.starts_with("model/")));
    assert!(client.incident(&target.host_id, "missing").unwrap().is_none());

    let case = client.case_file(&fleet.hosts[index], &format!("memory-{index}")).unwrap();
    let case = case.unwrap_or_else(|| panic!("no case file for node {index}"));
    let document = case.document().unwrap();
    assert_eq!(document.leading, "memory_cgroup_limit");
    assert_eq!(document.hypotheses.len(), 2);
    assert_eq!(document.hypotheses[1].falsifying, ["cgroup_memory_near_limit"]);
    assert_eq!(document.evidence.len(), 2);
    assert_eq!(document.probes[0].state, "observed");
    assert!(client.case_file(&fleet.hosts[0], "missing").unwrap().is_none());
}

#[test]
fn an_operator_client_reads_its_own_tenant_over_mutual_tls_and_no_other() {
    let fleet = fleet(2);
    let address = fleet.env.operator_address();
    let client = Client::remote_from_file(&address, "localhost", &fleet.operator).unwrap();
    assert_eq!(client.credential_tenant(), Some("acme"));
    assert_eq!(client.tenant(), None);
    let shown = format!("{client:?}");
    assert!(shown.contains("Remote") && shown.contains("acme"), "{shown}");
    for secret in ["PRIVATE", "BEGIN", "CERTIFICATE", "key:"] {
        assert!(!shown.contains(secret), "{secret} in {shown}");
    }
    let status = client.status().unwrap();
    assert_eq!(status.tenant.as_deref(), Some("acme"));
    assert_eq!(status.connected_hosts, 2);
    assert!(status.pin.is_none());
    assert_eq!(client.tenants().unwrap(), ["acme"]);
    assert_eq!(client.hosts().unwrap().items.len(), 2);
    let status = client.host_status(&fleet.hosts[0]).unwrap().unwrap();
    assert_eq!(status.status["running"], true);
    assert_eq!(client.incidents(&IncidentQuery::default()).unwrap().items.len(), 4);
    assert!(client.case_file(&fleet.hosts[0], "memory-0").unwrap().is_some());

    let other = client.clone().with_tenant("globex").unwrap();
    match other.hosts() {
        Err(SdkError::Forbidden { message }) => {
            assert!(message.contains("own tenant"), "{message}");
        }
        result => panic!("{result:?}"),
    }
    assert!(matches!(other.incidents(&IncidentQuery::default()), Err(SdkError::Forbidden { .. })));
    let named = client.with_tenant("acme").unwrap();
    assert_eq!(named.hosts().unwrap().items.len(), 2);

    let globex = fleet.env.enroll_operator("globex", "bob");
    let theirs = Client::remote_from_file(&address, "localhost", &globex).unwrap();
    assert_eq!(theirs.status().unwrap().tenant.as_deref(), Some("globex"));
    assert_eq!(theirs.hosts().unwrap().items.len(), 0);
    assert_eq!(theirs.incidents(&IncidentQuery::default()).unwrap().items.len(), 0);
    assert!(theirs.host_status(&fleet.hosts[0]).unwrap().is_none());
    assert!(theirs.case_file(&fleet.hosts[0], "memory-0").unwrap().is_none());
    let against_acme = theirs.with_tenant("acme").unwrap();
    assert!(matches!(against_acme.hosts(), Err(SdkError::Forbidden { .. })));
}

#[test]
fn a_host_certificate_and_a_revoked_operator_are_refused_and_nothing_is_read() {
    let fleet = fleet(1);
    let address = fleet.env.operator_address();
    let (host_identity, _) = fleet.env.enroll_host("acme", "intruder");
    let with_host = Client::remote_from_file(&address, "localhost", &host_identity).unwrap();
    assert!(with_host.status().is_err());
    assert!(with_host.hosts().is_err());

    let (operator, operator_id) = {
        let path = fleet.env.enroll_operator("acme", "carol");
        let identity = sysora_sdk::Identity::load(&path).unwrap().unwrap();
        let id = identity.info().host_id.clone();
        (path, id)
    };
    let client = Client::remote_from_file(&address, "localhost", &operator).unwrap();
    assert!(client.status().is_ok());
    let (code, value) = fleet.env.api(
        "POST",
        "/v1/revoke",
        Some(&json!({"tenant": "acme", "host_id": operator_id})),
    );
    assert_eq!(code, 200, "{value}");
    assert!(client.status().is_err());
    assert!(client.hosts().is_err());
}

#[test]
fn a_wrong_pin_a_wrong_name_and_a_dead_address_fail_cleanly() {
    let fleet = fleet(1);
    let address = fleet.env.operator_address();
    let identity = sysora_sdk::Identity::load(&fleet.operator).unwrap().unwrap();
    let wrong_name = Client::remote(&address, "not-the-hub.example", identity.clone()).unwrap();
    assert!(wrong_name.status().is_err());
    let mut info = identity.info().clone();
    info.hub_pin = "00".repeat(32);
    let wrong_pin = Client::remote(
        &address,
        "localhost",
        sysora_sdk::Identity::new(
            info,
            identity.key().clone(),
            identity.certificate_der().to_vec(),
        ),
    )
    .unwrap();
    assert!(wrong_pin.status().is_err());
    let dead = Client::remote("127.0.0.1:1", "localhost", identity)
        .unwrap()
        .with_limits(Limits { connect_timeout: Duration::from_secs(2), ..Limits::default() })
        .unwrap();
    assert!(matches!(dead.status(), Err(SdkError::Connect(_) | SdkError::Timeout("connect"))));
    let missing = Client::unix(fleet.env.dir.path().join("no.sock"), "acme").unwrap();
    assert!(matches!(missing.status(), Err(SdkError::Connect(_))));
}

#[test]
fn pages_are_bounded_and_the_total_bound_says_when_it_cut_a_listing() {
    let fleet = fleet(5);
    let client = Client::unix(fleet.env.socket(), "acme").unwrap().with_limits(limits(2)).unwrap();
    let first = client.hosts_page(None).unwrap();
    assert_eq!(first.hosts.len(), 2);
    let second = client.hosts_page(first.next.as_deref()).unwrap();
    assert_eq!(second.hosts.len(), 2);
    assert!(
        first
            .hosts
            .iter()
            .all(|host| !second.hosts.iter().any(|other| other.host_id == host.host_id))
    );
    assert_eq!(client.hosts().unwrap().items.len(), 5);
    let page = client.incidents_page(&IncidentQuery::default(), None).unwrap();
    assert_eq!(page.incidents.len(), 2);
    assert!(page.next.is_some());
    assert_eq!(client.incidents(&IncidentQuery::default()).unwrap().items.len(), 10);

    let capped = client.clone().with_limits(Limits { max_items: 3, ..limits(2) }).unwrap();
    let hosts = capped.hosts().unwrap();
    assert_eq!(hosts.items.len(), 3);
    assert!(hosts.truncated);
    let incidents = capped.incidents(&IncidentQuery::default()).unwrap();
    assert_eq!(incidents.items.len(), 3);
    assert!(incidents.truncated);
    let exact = client.with_limits(Limits { max_items: 10, ..limits(5) }).unwrap();
    let all = exact.incidents(&IncidentQuery::default()).unwrap();
    assert_eq!(all.items.len(), 10);
    assert!(!all.truncated);
}

#[test]
fn follow_reports_each_change_once_and_a_late_one_and_stops_on_request() {
    let mut fleet = fleet(2);
    let client = Client::unix(fleet.env.socket(), "acme").unwrap().with_limits(limits(10)).unwrap();
    let never = AtomicBool::new(false);
    let mut follower = client.follow(IncidentQuery::default(), FollowStart::Head).unwrap();
    assert_eq!(follower.interval(), MIN_FOLLOW_INTERVAL);
    let first = follower.poll(&never).unwrap().unwrap();
    assert_eq!(first.len(), 0);
    let started = Instant::now();
    assert_eq!(follower.poll(&never).unwrap().unwrap().len(), 0);
    assert!(started.elapsed() >= MIN_FOLLOW_INTERVAL, "{:?}", started.elapsed());

    fleet.parts[0]
        .sink
        .publish(&[incident(
            "boot-1",
            10,
            "network-1",
            IncidentChange::Opened,
            vec![member("threshold", "net.errors", "net.rx_errors", "errors", 2_000)],
        )])
        .unwrap();
    let mut seen = Vec::new();
    wait_for("the new incident in the feed", || {
        seen.extend(follower.poll(&never).unwrap().unwrap());
        seen.iter().any(|incident| incident.id == "network-1")
    });
    assert_eq!(seen.iter().filter(|incident| incident.id == "network-1").count(), 1);
    fleet.parts[0]
        .sink
        .publish(&[incident("boot-1", 11, "network-1", IncidentChange::Resolved, Vec::new())])
        .unwrap();
    let mut change = Vec::new();
    wait_for("the resolution in the feed", || {
        change.extend(follower.poll(&never).unwrap().unwrap());
        !change.is_empty()
    });
    assert_eq!(change.len(), 1);
    assert_eq!(change[0].state, IncidentState::Resolved);
    let cursor = follower.cursor().to_owned();
    assert_eq!(follower.poll(&never).unwrap().unwrap().len(), 0);
    assert_eq!(follower.cursor(), cursor);

    let mut resumed =
        client.follow(IncidentQuery::default(), FollowStart::Cursor(cursor.clone())).unwrap();
    assert_eq!(resumed.poll(&never).unwrap().unwrap().len(), 0);
    let mut from_start = client.follow(IncidentQuery::default(), FollowStart::Beginning).unwrap();
    assert_eq!(from_start.poll(&never).unwrap().unwrap().len(), 5);
    let mut one_host = client
        .follow(
            IncidentQuery { open_only: false, host: Some(fleet.hosts[1].clone()) },
            FollowStart::Beginning,
        )
        .unwrap();
    assert_eq!(one_host.poll(&never).unwrap().unwrap().len(), 2);

    let stop = AtomicBool::new(true);
    assert!(follower.poll(&stop).unwrap().is_none());
    assert!(
        client.follow(IncidentQuery::default(), FollowStart::Cursor("x".repeat(2000))).is_err()
    );
}

#[test]
fn the_client_refuses_to_start_without_what_it_needs() {
    let fleet = fleet(1);
    assert!(Client::unix(fleet.env.socket(), "").is_err());
    assert!(Client::unix(fleet.env.socket(), "a b").is_err());
    let identity = fleet.env.dir.path().join("missing.pem");
    assert!(matches!(
        Client::remote_from_file("127.0.0.1:1", "localhost", &identity),
        Err(SdkError::Config(_))
    ));
    let client = Client::unix(fleet.env.socket(), "acme").unwrap();
    assert!(client.host("").is_err());
    assert!(client.host(&"x".repeat(129)).is_err());
    assert!(client.case_file("h", "").is_err());
    assert!(client.with_limits(Limits { page_size: 0, ..Limits::default() }).is_err());
}
