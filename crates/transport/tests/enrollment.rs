#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::net::TcpListener;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use support::{TestDirectory, TestPki, hello};
use sysora_protocol::{
    ALPN_SESSION, EnrollResponse, ErrorCode, ErrorFrame, Limits, Message, RenewResponse,
};
use sysora_transport::{
    Accepted, ClientKey, EnrollmentToken, Fingerprint, Identity, Link, Role, TransportError,
    connect, enroll, enrollment_transcript, open_session, renew, renewal_transcript,
    verify_signature,
};

#[test]
fn enrollment_issues_a_certificate_for_a_key_that_never_left_the_agent() {
    let pki = Arc::new(TestPki::new());
    let directory = Arc::new(TestDirectory::default());
    let endpoint = pki.endpoint(Arc::clone(&directory) as _, Role::Host, true);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let token = EnrollmentToken::generate(pki.ca_pin).unwrap();
    let expected_hash = token.secret_hash();
    let server_pki = Arc::clone(&pki);
    let server_directory = Arc::clone(&directory);
    let server = thread::spawn(move || {
        let (tcp, _) = listener.accept().unwrap();
        let Accepted::Enroll(mut link) = endpoint.accept(tcp, Duration::from_secs(5)).unwrap()
        else {
            panic!("not an enrollment");
        };
        let Message::EnrollRequest(request) = link.receive(Some(Duration::from_secs(5))).unwrap()
        else {
            panic!("not an enroll request");
        };
        assert_eq!(Fingerprint::of(&request.token), expected_hash);
        let transcript =
            enrollment_transcript(&expected_hash, &server_pki.ca_pin, &request.public_key);
        verify_signature(&request.public_key, &transcript, &request.proof).unwrap();
        let certificate = server_pki.certificate_from_public(&request.public_key, "host-77");
        let identity_fingerprint = Fingerprint::of(&certificate);
        server_directory.add_credential(identity_fingerprint, "acme", "host-77", Role::Host);
        link.send(&Message::EnrollResponse(EnrollResponse {
            certificate,
            ca_certificate: server_pki.ca_der.as_ref().to_vec(),
            host_id: "host-77".to_owned(),
            tenant: "acme".to_owned(),
            not_after_ms: 2_000_000_000_000,
            renew_after_ms: 1_900_000_000_000,
        }))
        .unwrap();
        thread::sleep(Duration::from_millis(100));
    });
    let settings = pki.settings(address);
    let identity = enroll(&settings, &token, "0.0.0-test", "node-1").unwrap();
    assert_eq!(identity.info().host_id, "host-77");
    assert_eq!(identity.info().tenant, "acme");
    assert_eq!(identity.info().hub_pin, pki.ca_pin.to_hex());
    assert_eq!(identity.info().renew_after_ms, 1_900_000_000_000);
    server.join().unwrap();
}

#[test]
fn an_error_from_the_hub_surfaces_without_an_identity() {
    let pki = TestPki::new();
    let directory = Arc::new(TestDirectory::default());
    let endpoint = pki.endpoint(directory, Role::Host, true);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (tcp, _) = listener.accept().unwrap();
        let Accepted::Enroll(mut link) = endpoint.accept(tcp, Duration::from_secs(5)).unwrap()
        else {
            panic!("not an enrollment");
        };
        link.receive(Some(Duration::from_secs(5))).unwrap();
        link.send(&Message::Error(ErrorFrame::new(
            ErrorCode::InvalidToken,
            "the token is not valid",
            true,
        )))
        .unwrap();
        thread::sleep(Duration::from_millis(100));
    });
    let token = EnrollmentToken::generate(pki.ca_pin).unwrap();
    let error = enroll(&pki.settings(address), &token, "0.0.0-test", "node-1").unwrap_err();
    assert!(
        matches!(&error, TransportError::Peer(frame) if frame.code == ErrorCode::InvalidToken),
        "{error}"
    );
    server.join().unwrap();
}

#[test]
fn the_enrollment_protocol_is_refused_when_the_endpoint_does_not_serve_it() {
    let pki = TestPki::new();
    let directory = Arc::new(TestDirectory::default());
    let endpoint = pki.endpoint(directory, Role::Host, false);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (tcp, _) = listener.accept().unwrap();
        endpoint.accept(tcp, Duration::from_secs(5)).is_err()
    });
    let token = EnrollmentToken::generate(pki.ca_pin).unwrap();
    assert!(enroll(&pki.settings(address), &token, "0.0.0-test", "node-1").is_err());
    assert!(server.join().unwrap());
}

#[test]
fn a_token_for_another_hub_is_refused_by_the_agent() {
    let pki = TestPki::new();
    let directory = Arc::new(TestDirectory::default());
    let endpoint = pki.endpoint(directory, Role::Host, true);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (tcp, _) = listener.accept().unwrap();
        let _ = endpoint.accept(tcp, Duration::from_secs(5)).map(|accepted| {
            if let Accepted::Enroll(mut link) = accepted {
                let _ = link.receive(Some(Duration::from_secs(2)));
            }
        });
    });
    let token = EnrollmentToken::generate(Fingerprint::of(b"another hub")).unwrap();
    assert!(enroll(&pki.settings(address), &token, "0.0.0-test", "node-1").is_err());
    server.join().unwrap();
}

#[test]
fn renewal_returns_a_certificate_for_a_new_key_on_the_open_session() {
    let pki = Arc::new(TestPki::new());
    let directory = Arc::new(TestDirectory::default());
    let identity = pki.identity("host-1");
    directory.add(&identity, Role::Host);
    let endpoint = pki.endpoint(Arc::clone(&directory) as _, Role::Host, false);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server_pki = Arc::clone(&pki);
    let server = thread::spawn(move || {
        let (tcp, _) = listener.accept().unwrap();
        let Accepted::Session(mut link) = endpoint.accept(tcp, Duration::from_secs(5)).unwrap()
        else {
            panic!("not a session");
        };
        link.receive(Some(Duration::from_secs(5))).unwrap();
        link.send(&Message::Welcome(sysora_protocol::Welcome {
            protocol: 1,
            session_id: 9,
            ..Default::default()
        }))
        .unwrap();
        let Message::RenewRequest(request) = link.receive(Some(Duration::from_secs(5))).unwrap()
        else {
            panic!("not a renew request");
        };
        let transcript = renewal_transcript(9, &server_pki.ca_pin, &request.public_key);
        verify_signature(&request.public_key, &transcript, &request.proof).unwrap();
        let certificate = server_pki.certificate_from_public(&request.public_key, "host-1");
        link.send(&Message::RenewResponse(RenewResponse {
            certificate,
            not_after_ms: 3_000_000_000_000,
            renew_after_ms: 2_900_000_000_000,
        }))
        .unwrap();
        thread::sleep(Duration::from_millis(100));
    });
    let settings = pki.settings(address);
    let mut link = connect(&settings, Some(&identity), ALPN_SESSION).unwrap();
    let welcome =
        open_session(&mut link, hello("boot-1"), settings.io_timeout, &Limits::default()).unwrap();
    let renewed = renew(&mut link, &identity, welcome.session_id, settings.io_timeout).unwrap();
    assert_ne!(renewed.fingerprint(), identity.fingerprint());
    assert_ne!(renewed.key().public_key(), identity.key().public_key());
    assert_eq!(renewed.info().not_after_ms, 3_000_000_000_000);
    assert_eq!(renewed.info().host_id, identity.info().host_id);
    server.join().unwrap();
}

#[test]
fn proofs_bind_the_token_the_hub_and_the_key() {
    let key = ClientKey::generate().unwrap();
    let other = ClientKey::generate().unwrap();
    let token = Fingerprint::of(b"token");
    let pin = Fingerprint::of(b"hub");
    let transcript = enrollment_transcript(&token, &pin, key.public_key());
    let proof = key.sign(&transcript).unwrap();
    verify_signature(key.public_key(), &transcript, &proof).unwrap();
    assert!(verify_signature(other.public_key(), &transcript, &proof).is_err());
    let other_token = enrollment_transcript(&Fingerprint::of(b"other"), &pin, key.public_key());
    assert!(verify_signature(key.public_key(), &other_token, &proof).is_err());
    let other_hub = enrollment_transcript(&token, &Fingerprint::of(b"other hub"), key.public_key());
    assert!(verify_signature(key.public_key(), &other_hub, &proof).is_err());
    assert!(verify_signature(key.public_key(), &transcript, &proof[..proof.len() - 1]).is_err());
    assert!(verify_signature(&[0; 65], &transcript, &proof).is_err());
    let renewal = renewal_transcript(7, &pin, key.public_key());
    assert!(verify_signature(key.public_key(), &renewal, &proof).is_err());
    assert_ne!(
        renewal_transcript(7, &pin, key.public_key()),
        renewal_transcript(8, &pin, key.public_key())
    );
}

#[test]
fn tokens_round_trip_and_reject_malformed_text() {
    let pin = Fingerprint::of(b"hub");
    let token = EnrollmentToken::generate(pin).unwrap();
    let text = token.encode();
    assert!(text.starts_with("sysora1."));
    assert_eq!(EnrollmentToken::parse(&text).unwrap(), token);
    assert_eq!(EnrollmentToken::parse(&format!("  {text}\n")).unwrap(), token);
    assert_eq!(token.pin(), pin);
    assert_ne!(EnrollmentToken::generate(pin).unwrap().encode(), text);
    let debug = format!("{token:?}");
    assert!(!debug.contains(&text[text.rfind('.').unwrap() + 1..]), "{debug}");
    let hex = |n: usize| "a".repeat(n);
    let bad = [
        String::new(),
        "sysora1".to_owned(),
        format!("sysora2.{}.{}", hex(64), hex(64)),
        format!("sysora1.{}", hex(64)),
        format!("sysora1.{}.{}.{}", hex(64), hex(64), hex(64)),
        format!("sysora1.{}.{}", hex(63), hex(64)),
        format!("sysora1.{}.{}", hex(64), hex(65)),
        format!("sysora1.{}.{}", "g".repeat(64), hex(64)),
        format!("sysora1.{}.{}", hex(64), "é".repeat(32)),
    ];
    for text in bad {
        assert!(EnrollmentToken::parse(&text).is_err(), "{text:?}");
    }
}

#[test]
fn fingerprints_parse_print_and_compare() {
    let fingerprint = Fingerprint::of(b"abc");
    assert_eq!(
        fingerprint.to_hex(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(Fingerprint::from_hex(&fingerprint.to_hex().to_uppercase()).unwrap(), fingerprint);
    assert!(Fingerprint::from_hex("abc").is_err());
    assert!(Fingerprint::from_hex(&"z".repeat(64)).is_err());
    assert_eq!(format!("{fingerprint}"), fingerprint.to_hex());
}

#[test]
fn identity_files_round_trip_and_refuse_to_be_shared() {
    use std::os::unix::fs::PermissionsExt;
    let pki = TestPki::new();
    let identity = pki.identity("host-1");
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("identity.pem");
    assert!(Identity::load(&path).unwrap().is_none());
    identity.save(&path).unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    let loaded = Identity::load(&path).unwrap().unwrap();
    assert_eq!(loaded.info(), identity.info());
    assert_eq!(loaded.fingerprint(), identity.fingerprint());
    assert_eq!(loaded.key().public_key(), identity.key().public_key());
    assert!(!directory.path().join("identity.tmp").exists());
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("BEGIN PRIVATE KEY") && text.contains("BEGIN CERTIFICATE"));
    let debug = format!("{loaded:?}");
    assert!(!debug.contains("PRIVATE"), "{debug}");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
    assert!(Identity::load(&path).is_err());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::write(&path, "not a pem file").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(Identity::load(&path).is_err());
    std::fs::write(&path, vec![b'a'; 70 * 1024]).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(Identity::load(&path).is_err());
}

#[test]
fn renewal_and_expiry_follow_the_stored_times() {
    let pki = TestPki::new();
    let mut identity = pki.identity("host-1");
    let mut info = identity.info().clone();
    info.renew_after_ms = 1_000;
    info.not_after_ms = 2_000;
    identity = Identity::new(info, identity.key().clone(), identity.certificate_der().to_vec());
    assert!(!identity.needs_renewal(999));
    assert!(identity.needs_renewal(1_000));
    assert!(!identity.is_expired(1_999));
    assert!(identity.is_expired(2_000));
}
