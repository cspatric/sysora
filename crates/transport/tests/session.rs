#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::ServerName;
use rustls::{ClientConnection, HandshakeKind, StreamOwned};
use sysora_protocol::Message;

use support::{TestDirectory, TestPki, expect_error, hello, serve_sessions};
use sysora_protocol::ALPN_SESSION;
use sysora_protocol::Limits;
use sysora_transport::{
    CredentialRefusal, Fingerprint, Link, Role, client_config, connect, open_session,
};

const WAIT: Duration = Duration::from_secs(10);

fn dial(
    pki: &TestPki,
    address: std::net::SocketAddr,
    identity: Option<&sysora_transport::Identity>,
) -> Result<sysora_protocol::Welcome, sysora_transport::TransportError> {
    let settings = pki.settings(address);
    let mut link = connect(&settings, identity, ALPN_SESSION)?;
    let result = open_session(&mut link, hello("boot-1"), settings.io_timeout, &Limits::default());
    link.close();
    result
}

#[test]
fn a_known_certificate_opens_a_session_and_the_hub_sees_its_fingerprint() {
    let pki = TestPki::new();
    let directory = Arc::new(TestDirectory::default());
    let identity = pki.identity("host-1");
    directory.add(&identity, Role::Host);
    let (address, outcomes, handle) = serve_sessions(pki.endpoint(directory, Role::Host, false), 1);
    let welcome = dial(&pki, address, Some(&identity)).unwrap();
    assert_eq!(welcome.session_id, 5);
    assert_eq!(welcome.window, 2);
    let outcome = outcomes.recv_timeout(WAIT).unwrap().unwrap();
    assert_eq!(outcome, format!("session boot-1 {}", identity.fingerprint()));
    handle.join().unwrap();
}

#[test]
fn a_client_with_the_wrong_pin_never_reaches_the_hub_logic() {
    let pki = TestPki::new();
    let directory = Arc::new(TestDirectory::default());
    let identity = pki.identity("host-1");
    directory.add(&identity, Role::Host);
    let (address, outcomes, handle) = serve_sessions(pki.endpoint(directory, Role::Host, false), 1);
    let mut settings = pki.settings(address);
    settings.pin = Fingerprint::of(b"another hub");
    let mut link = connect(&settings, Some(&identity), ALPN_SESSION).unwrap();
    let error = expect_error(open_session(
        &mut link,
        hello("boot-1"),
        settings.io_timeout,
        &Limits::default(),
    ));
    assert!(
        error.to_string().to_lowercase().contains("issuer")
            || error.to_string().contains("certificate"),
        "{error}"
    );
    assert!(outcomes.recv_timeout(WAIT).unwrap().is_err());
    handle.join().unwrap();
}

#[test]
fn a_session_without_a_client_certificate_is_refused() {
    let pki = TestPki::new();
    let directory = Arc::new(TestDirectory::default());
    let (address, outcomes, handle) = serve_sessions(pki.endpoint(directory, Role::Host, false), 1);
    let _ = dial(&pki, address, None).unwrap_err();
    assert!(outcomes.recv_timeout(WAIT).unwrap().is_err());
    handle.join().unwrap();
}

#[test]
fn revoked_retired_and_unknown_certificates_are_refused() {
    let pki = TestPki::new();
    let directory = Arc::new(TestDirectory::default());
    let revoked = pki.identity("revoked");
    let retired = pki.identity("retired");
    let unknown = pki.identity("unknown");
    directory.add(&revoked, Role::Host);
    directory.add(&retired, Role::Host);
    directory.refuse(&revoked, CredentialRefusal::Revoked);
    directory.refuse(&retired, CredentialRefusal::Retired);
    let (address, outcomes, handle) = serve_sessions(pki.endpoint(directory, Role::Host, false), 3);
    for identity in [&revoked, &retired, &unknown] {
        let result = dial(&pki, address, Some(identity));
        assert!(result.is_err(), "{} was accepted", identity.info().host_id);
        let outcome = outcomes.recv_timeout(WAIT).unwrap();
        assert!(outcome.is_err(), "{} reached the Hub logic", identity.info().host_id);
    }
    handle.join().unwrap();
}

#[test]
fn a_host_certificate_is_refused_by_an_operator_endpoint() {
    let pki = TestPki::new();
    let directory = Arc::new(TestDirectory::default());
    let host = pki.identity("host-1");
    let operator = pki.identity("operator-1");
    directory.add(&host, Role::Host);
    directory.add(&operator, Role::Operator);
    let (address, outcomes, handle) =
        serve_sessions(pki.endpoint(directory, Role::Operator, false), 2);
    assert!(dial(&pki, address, Some(&host)).is_err());
    assert!(outcomes.recv_timeout(WAIT).unwrap().is_err());
    assert!(dial(&pki, address, Some(&operator)).is_ok());
    assert!(outcomes.recv_timeout(WAIT).unwrap().is_ok());
    handle.join().unwrap();
}

#[test]
fn the_hub_never_resumes_a_session_so_a_revocation_applies_at_once() {
    let pki = TestPki::new();
    let directory = Arc::new(TestDirectory::default());
    let identity = pki.identity("host-1");
    directory.add(&identity, Role::Host);
    let (address, outcomes, handle) =
        serve_sessions(pki.endpoint(Arc::clone(&directory) as _, Role::Host, false), 3);
    let config = client_config(pki.ca_pin, Some(&identity), ALPN_SESSION).unwrap();
    let frame = Message::Hello(hello("boot-1")).encode(&Limits::default()).unwrap();
    let exchange = || {
        let tcp = TcpStream::connect(address).unwrap();
        tcp.set_read_timeout(Some(WAIT)).unwrap();
        let name = ServerName::try_from("localhost").unwrap();
        let mut stream =
            StreamOwned::new(ClientConnection::new(Arc::clone(&config), name).unwrap(), tcp);
        stream.write_all(&frame).unwrap();
        let mut first = [0_u8; 1];
        let read = stream.read(&mut first);
        (read.is_ok(), stream.conn.handshake_kind())
    };
    let (served, kind) = exchange();
    assert!(served);
    assert_eq!(kind, Some(HandshakeKind::Full));
    assert!(outcomes.recv_timeout(WAIT).unwrap().is_ok());
    let (served, kind) = exchange();
    assert!(served);
    assert_eq!(kind, Some(HandshakeKind::Full), "the second connection resumed the first");
    assert!(outcomes.recv_timeout(WAIT).unwrap().is_ok());
    directory.refuse(&identity, CredentialRefusal::Revoked);
    let (served, _) = exchange();
    assert!(!served, "a revoked certificate was served");
    assert!(outcomes.recv_timeout(WAIT).unwrap().is_err());
    handle.join().unwrap();
}

#[test]
fn the_welcome_limits_are_validated_and_clamped_by_the_agent() {
    let pki = TestPki::new();
    let directory = Arc::new(TestDirectory::default());
    let identity = pki.identity("host-1");
    directory.add(&identity, Role::Host);
    let (address, _outcomes, handle) =
        serve_sessions(pki.endpoint(directory, Role::Host, false), 1);
    let settings = pki.settings(address);
    let mut link = connect(&settings, Some(&identity), ALPN_SESSION).unwrap();
    let ceiling = Limits {
        max_frame_bytes: 256 * 1024,
        max_record_bytes: 16 * 1024,
        max_case_file_bytes: 64 * 1024,
        max_batch_records: 64,
    };
    let welcome = open_session(&mut link, hello("boot-1"), settings.io_timeout, &ceiling).unwrap();
    assert_eq!(welcome.limits, ceiling);
    handle.join().unwrap();
}
