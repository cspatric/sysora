#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use serde_json::json;
use support::{
    Env, case, due, exchange, finding, incident, operator_env, plain_agent, producer, report,
    status_line, wait_for,
};
use sysora_agent::{Outbound, Sink};
use sysora_observers::IncidentChange;
use sysora_telemetry::Timestamp;
use sysora_transport::{ALPN_HTTP, EnrollmentToken, enroll};
use sysora_uplink::LinkState;

fn at(millis: u64) -> Timestamp {
    Timestamp::from_unix_millis(1_700_000_000_000 + millis)
}

fn get(path: &str) -> Vec<u8> {
    format!("GET {path} HTTP/1.1\r\nHost: hub\r\nConnection: close\r\n\r\n").into_bytes()
}

#[test]
fn an_operator_reads_its_own_tenant_over_mutual_tls() {
    let env = operator_env();
    let (host_identity, host) = env.enroll_host("acme", "node-1");
    let mut parts = producer(&env, &host_identity, &env.hub.address().to_string(), "boot-1", "a");
    wait_for("the link", || parts.uplink.stats().connected());
    assert!(due(&mut parts));
    parts.outbound.status(&report(1), at(1_000));
    parts.outbound.case_file(&case("memory-1", 0.7, 0), at(2_000));
    parts.sink.publish(&[incident("boot-1", 1, "memory-1", IncidentChange::Opened)]).unwrap();
    wait_for("the incident", || !env.incidents("acme").is_empty());
    wait_for("the case file", || {
        env.api("GET", &format!("/v1/cases?tenant=acme&host={host}&id=memory-1"), None).0 == 200
    });
    wait_for("the status", || env.hosts("acme")[0]["status"]["ticks"] == 1);
    let (operator, operator_id) = env.enroll_operator("acme", "alice");
    assert!(operator_id.starts_with("op_alice_"), "{operator_id}");

    let (code, hosts) = env.operator_get(&operator, "/v1/hosts").unwrap();
    assert_eq!(code, 200, "{hosts}");
    assert_eq!(hosts["tenant"], "acme");
    assert_eq!(hosts["hosts"][0]["host_id"], host.as_str());
    assert_eq!(hosts["hosts"][0]["connected"], true);
    assert_eq!(hosts["hosts"][0]["status"]["ticks"], 1);
    let (_, named) = env.operator_get(&operator, "/v1/hosts?tenant=acme").unwrap();
    assert_eq!(named, hosts);
    let (code, status) =
        env.operator_get(&operator, &format!("/v1/hosts/status?host={host}")).unwrap();
    assert_eq!(code, 200, "{status}");
    assert_eq!(status["status"]["running"], true);
    let (_, incidents) = env.operator_get(&operator, "/v1/incidents?open=true").unwrap();
    assert_eq!(incidents["incidents"][0]["id"], "memory-1");
    let (code, case_file) =
        env.operator_get(&operator, &format!("/v1/cases?host={host}&id=memory-1")).unwrap();
    assert_eq!(code, 200, "{case_file}");
    assert_eq!(case_file["content"]["id"], "memory-1");
    let (_, summary) = env.operator_get(&operator, "/v1/status").unwrap();
    assert_eq!(summary["tenant"], "acme");
    assert_eq!(summary["connected_hosts"], 1);
    assert!(summary.get("pin").is_none());
    let (_, tenants) = env.operator_get(&operator, "/v1/tenants").unwrap();
    assert_eq!(tenants["tenants"], json!(["acme"]));
    parts.uplink.stop();
}

#[test]
fn an_operator_cannot_name_or_reach_another_tenant() {
    let env = operator_env();
    let (acme_host, acme_id) = env.enroll_host("acme", "node-1");
    let (globex_host, globex_id) = env.enroll_host("globex", "node-1");
    let mut globex = plain_agent(&env, &globex_host, "node-1");
    globex.sink.publish(&[incident("boot-1", 1, "secret-1", IncidentChange::Opened)]).unwrap();
    wait_for("the globex incident", || !env.incidents("globex").is_empty());
    let mut acme = producer(&env, &acme_host, &env.hub.address().to_string(), "boot-1", "a");
    acme.outbound.case_file(&case("mine", 0.5, 0), at(1));
    wait_for("the acme case", || {
        env.api("GET", &format!("/v1/cases?tenant=acme&host={acme_id}&id=mine"), None).0 == 200
    });
    let (operator, _) = env.enroll_operator("acme", "alice");

    for target in [
        "/v1/hosts?tenant=globex".to_owned(),
        "/v1/incidents?tenant=globex".to_owned(),
        "/v1/hosts?tenant=acme&tenant=globex".to_owned(),
        "/v1/hosts?tenant=globex&tenant=acme".to_owned(),
        format!("/v1/hosts/status?tenant=globex&host={globex_id}"),
        format!("/v1/cases?tenant=globex&host={globex_id}&id=secret-1"),
    ] {
        let (code, body) = env.operator_get(&operator, &target).unwrap();
        assert_eq!(code, 403, "{target}: {body}");
        assert!(!body.to_string().contains("globex-"), "{body}");
    }
    let (_, incidents) = env.operator_get(&operator, "/v1/incidents").unwrap();
    assert_eq!(incidents["incidents"].as_array().unwrap().len(), 0);
    let (_, hosts) = env.operator_get(&operator, "/v1/hosts").unwrap();
    assert_eq!(hosts["hosts"].as_array().unwrap().len(), 1);
    assert_eq!(hosts["hosts"][0]["host_id"], acme_id.as_str());
    let (code, _) =
        env.operator_get(&operator, &format!("/v1/hosts/status?host={globex_id}")).unwrap();
    assert_eq!(code, 404);
    let (code, _) =
        env.operator_get(&operator, &format!("/v1/cases?host={globex_id}&id=secret-1")).unwrap();
    assert_eq!(code, 404);
    let (_, tenants) = env.operator_get(&operator, "/v1/tenants").unwrap();
    assert_eq!(tenants["tenants"], json!(["acme"]));

    let (other, _) = env.enroll_operator("globex", "bob");
    let (_, incidents) = env.operator_get(&other, "/v1/incidents").unwrap();
    assert_eq!(incidents["incidents"][0]["id"], "secret-1");
    globex.uplink.stop();
    acme.uplink.stop();
}

#[test]
fn a_host_certificate_is_not_an_operator_certificate_and_the_reverse() {
    let env = operator_env();
    let (host_identity, _) = env.enroll_host("acme", "node-1");
    let (operator, _) = env.enroll_operator("acme", "alice");
    assert!(env.operator_get(&host_identity, "/v1/hosts").is_err());
    let mut stream = env.operator_stream(Some(&host_identity), ALPN_HTTP).unwrap();
    assert_eq!(exchange(&mut stream, &get("/v1/hosts")), "");
    let agent = plain_agent(&env, &operator, "impostor");
    wait_for("a refusal", || agent.uplink.stats().state == LinkState::Refused);
    assert_eq!(env.hosts("acme").len(), 1);
    assert_eq!(env.records("acme"), 0);
    agent.uplink.stop();
    assert_eq!(env.operator_get(&operator, "/v1/hosts").unwrap().0, 200);
}

#[test]
fn a_client_without_a_certificate_or_the_right_protocol_is_refused() {
    let env = operator_env();
    let (operator, _) = env.enroll_operator("acme", "alice");
    let mut bare = env.operator_stream(None, ALPN_HTTP).unwrap();
    assert_eq!(exchange(&mut bare, &get("/v1/hosts")), "");
    let mut wrong = env.operator_stream(Some(&operator), b"h2").unwrap();
    assert_eq!(exchange(&mut wrong, &get("/v1/hosts")), "");
    let mut framed = env.operator_stream(Some(&operator), b"sysora/1").unwrap();
    assert_eq!(exchange(&mut framed, &get("/v1/hosts")), "");
    assert_eq!(env.operator_get(&operator, "/v1/hosts").unwrap().0, 200);
}

#[test]
fn a_revoked_or_expired_operator_is_refused_and_the_listing_says_so() {
    let env = operator_env();
    let (alice, alice_id) = env.enroll_operator("acme", "alice");
    let (bob, bob_id) = env.enroll_operator("acme", "bob");
    let (carol, carol_id) = env.enroll_operator("acme", "carol");
    for identity in [&alice, &bob, &carol] {
        assert_eq!(env.operator_get(identity, "/v1/hosts").unwrap().0, 200);
    }
    let (code, answer) =
        env.api("POST", "/v1/revoke", Some(json!({"tenant": "acme", "host_id": alice_id})));
    assert_eq!(code, 200, "{answer}");
    assert_eq!(answer["revoked_credentials"], 1);
    assert!(env.operator_get(&alice, "/v1/hosts").is_err());
    assert_eq!(env.operator_get(&bob, "/v1/hosts").unwrap().0, 200);

    let connection = rusqlite::Connection::open(env.dir.path().join("hub").join("hub.db")).unwrap();
    connection
        .execute("UPDATE credentials SET valid_until_ms = 1 WHERE host_id = ?1", [&carol_id])
        .unwrap();
    assert!(env.operator_get(&carol, "/v1/hosts").is_err());

    let listing = env.get("/v1/operators?tenant=acme");
    let states: BTreeMap<String, String> = listing["operators"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["operator_id"].as_str().unwrap().to_owned(),
                row["credential"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        states,
        BTreeMap::from([
            (alice_id.clone(), "revoked".to_owned()),
            (bob_id, "active".to_owned()),
            (carol_id, "expired".to_owned()),
        ])
    );
    let (code, _) =
        env.api("POST", "/v1/revoke", Some(json!({"tenant": "acme", "host_id": "nobody"})));
    assert_eq!(code, 404);
    let (code, _) =
        env.api("POST", "/v1/revoke", Some(json!({"tenant": "globex", "host_id": alice_id})));
    assert_eq!(code, 404);
    assert_eq!(env.get("/v1/operators?tenant=globex")["operators"], json!([]));
}

#[test]
fn the_operator_listener_has_no_write_route_and_no_other_verb() {
    let env = operator_env();
    let (_, host_id) = env.enroll_host("acme", "node-1");
    let (operator, _) = env.enroll_operator("acme", "alice");
    let body = json!({"tenant": "acme", "host_id": host_id}).to_string();
    for verb in ["POST", "PUT", "DELETE", "PATCH"] {
        for path in ["/v1/revoke", "/v1/enroll", "/v1/hosts"] {
            let request = format!(
                "{verb} {path} HTTP/1.1\r\nHost: hub\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            let response = env.exchange(&operator, request.as_bytes());
            assert!(status_line(&response).contains("405"), "{verb} {path}: {response}");
            assert!(response.contains("Allow: GET"), "{response}");
        }
    }
    for path in ["/v1/revoke", "/v1/enroll", "/v1/pin", "/v1/operators", "/", "/v1/unknown"] {
        let response = env.exchange(&operator, &get(path));
        assert!(status_line(&response).contains("404"), "{path}: {response}");
    }
    let hosts = env.hosts("acme");
    assert_eq!(hosts[0]["credential"], "active");
    assert_eq!(env.get("/v1/operators?tenant=acme")["operators"][0]["credential"], "active");
    assert_eq!(env.operator_get(&operator, "/v1/hosts").unwrap().0, 200);
    let (code, answer) =
        env.api("POST", "/v1/enroll", Some(json!({"tenant": "acme", "role": "root"})));
    assert_eq!(code, 400, "{answer}");
}

#[test]
fn oversized_malformed_and_bodied_requests_are_refused_and_the_listener_survives() {
    let env = operator_env();
    let (operator, _) = env.enroll_operator("acme", "alice");
    let padding = "a".repeat(9 * 1024);
    let request = format!("GET /v1/hosts HTTP/1.1\r\nHost: hub\r\nX-Pad: {padding}\r\n\r\n");
    let response = env.exchange(&operator, request.as_bytes());
    assert!(status_line(&response).contains("431"), "{response}");
    let response =
        env.exchange(&operator, b"GET /v1/hosts HTTP/1.1\r\nContent-Length: 4\r\n\r\nabcd");
    assert!(status_line(&response).contains("400"), "{response}");
    let response = env.exchange(
        &operator,
        b"GET /v1/hosts HTTP/1.1\r\nHost: hub\r\n\r\nGET /v1/hosts HTTP/1.1\r\n\r\n",
    );
    assert!(status_line(&response).contains("400"), "{response}");
    let response =
        env.exchange(&operator, b"GET /v1/hosts HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n");
    assert!(status_line(&response).contains("400"), "{response}");
    for junk in [
        &b"\x00\x01\x02\x03\r\n\r\n"[..],
        b"HELLO\r\n\r\n",
        b"GET\r\n\r\n",
        b"GET /\xff HTTP/1.1\r\n\r\n",
    ] {
        let response = env.exchange(&operator, junk);
        let line = status_line(&response);
        assert!(line.contains("400") || line.contains("405"), "{junk:?}: {response}");
    }
    let response = env.exchange(&operator, b"GET /v1/hosts?tenant=%zz HTTP/1.1\r\n\r\n");
    assert!(status_line(&response).contains("400"), "{response}");
    assert_eq!(env.operator_get(&operator, "/v1/hosts").unwrap().0, 200);
}

#[test]
fn a_stalled_or_slow_client_is_cut_at_the_request_timeout() {
    let env = Env::with(|settings| {
        "127.0.0.1:0".clone_into(&mut settings.operator_listen);
        settings.operator_request_timeout = Duration::from_secs(1);
    });
    let (operator, _) = env.enroll_operator("acme", "alice");

    let started = Instant::now();
    let mut stream = env.operator_stream(Some(&operator), ALPN_HTTP).unwrap();
    let mut cut = false;
    for byte in b"GET /v1/hosts HTTP/1.1\r\nHost: hub\r\nX-Slow: yes\r\n".iter().cycle().take(40) {
        if stream.write_all(&[*byte]).and_then(|()| stream.flush()).is_err() {
            cut = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let mut remainder = Vec::new();
    let _ = stream.read_to_end(&mut remainder);
    assert!(cut || String::from_utf8_lossy(&remainder).contains("408"), "never cut");
    assert!(started.elapsed() < Duration::from_secs(6), "{:?}", started.elapsed());

    for prefix in [&b""[..], &[0x16, 0x03, 0x01, 0x02, 0x00][..]] {
        let started = Instant::now();
        let mut raw = TcpStream::connect(env.operator_address()).unwrap();
        raw.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        raw.write_all(prefix).unwrap();
        let mut byte = [0_u8; 1];
        let outcome = raw.read(&mut byte);
        assert!(matches!(outcome, Ok(0) | Err(_)), "{outcome:?}");
        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_millis(800) && elapsed < Duration::from_secs(4),
            "{elapsed:?}"
        );
    }
    assert_eq!(env.operator_get(&operator, "/v1/hosts").unwrap().0, 200);
}

#[test]
fn a_connection_flood_is_capped_and_never_touches_host_sessions() {
    let env = Env::with(|settings| {
        "127.0.0.1:0".clone_into(&mut settings.operator_listen);
        settings.operator_max_connections = 4;
        settings.operator_max_per_address = 2;
        settings.operator_request_timeout = Duration::from_secs(4);
    });
    let (host_identity, _) = env.enroll_host("acme", "node-1");
    let (operator, _) = env.enroll_operator("acme", "alice");
    let mut parts = plain_agent(&env, &host_identity, "node-1");
    wait_for("the link", || parts.uplink.stats().connected());

    let flood: Vec<TcpStream> = (0..24)
        .map(|_| {
            let stream = TcpStream::connect(env.operator_address()).unwrap();
            stream.set_read_timeout(Some(Duration::from_millis(1200))).unwrap();
            stream
        })
        .collect();
    std::thread::sleep(Duration::from_millis(300));
    let mut closed = 0;
    let mut alive = 0;
    for mut stream in flood {
        let mut byte = [0_u8; 1];
        match stream.read(&mut byte) {
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                alive += 1;
            }
            _ => closed += 1,
        }
    }
    assert_eq!((alive, closed), (2, 22));

    parts.sink.publish(&[finding("boot-1", 1)]).unwrap();
    wait_for("a record from the host", || env.records("acme") == 1);
    assert!(parts.uplink.stats().connected());
    assert_eq!(env.hosts("acme").len(), 1);
    wait_for("the listener to recover", || {
        env.operator_get(&operator, "/v1/hosts").is_ok_and(|(code, _)| code == 200)
    });
    parts.uplink.stop();
}

#[test]
fn operator_tokens_are_single_use_bound_to_their_role_and_capped_per_tenant() {
    let env = operator_env();
    let token = env.operator_token("acme", "alice");
    let parsed = EnrollmentToken::parse(&token).unwrap();
    let settings = env.client_settings(&env.hub.address().to_string());
    let identity = enroll(&settings, &parsed, "0.1", "alice").unwrap();
    assert!(identity.info().host_id.starts_with("op_alice_"));
    assert!(enroll(&settings, &parsed, "0.1", "alice").is_err());
    assert_eq!(env.hosts("acme").len(), 0);
    let host_token = EnrollmentToken::parse(&env.token("acme", "node-1")).unwrap();
    let host = enroll(&settings, &host_token, "0.1", "node-1").unwrap();
    assert!(!host.info().host_id.starts_with("op_"));
    assert_eq!(env.hosts("acme").len(), 1);
    assert_eq!(env.get("/v1/operators?tenant=acme")["operators"].as_array().unwrap().len(), 1);
    for index in 1..64 {
        env.enroll_operator("acme", &format!("op{index}"));
    }
    let overflow = EnrollmentToken::parse(&env.operator_token("acme", "one-too-many")).unwrap();
    assert!(enroll(&settings, &overflow, "0.1", "x").is_err());
    let other = EnrollmentToken::parse(&env.operator_token("globex", "bob")).unwrap();
    assert!(enroll(&settings, &other, "0.1", "bob").is_ok());
}
