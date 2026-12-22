#![allow(clippy::unwrap_used, clippy::panic)]

mod support;

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use support::{TestDirectory, TestPki};
use sysora_transport::{
    ALPN_HTTP, CredentialRefusal, Identity, Role, StreamEndpoint, TransportError, open_stream,
};

type Outcome = Result<String, String>;

fn endpoint(pki: &TestPki, directory: Arc<TestDirectory>, role: Role) -> Arc<StreamEndpoint> {
    Arc::new(
        StreamEndpoint::new(&pki.server_identity(), &pki.ca_der, directory, role, ALPN_HTTP)
            .unwrap(),
    )
}

fn serve(
    endpoint: Arc<StreamEndpoint>,
    connections: usize,
    budget: Duration,
) -> (SocketAddr, Receiver<Outcome>, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (sender, receiver) = mpsc::channel();
    let handle = thread::spawn(move || {
        for _ in 0..connections {
            let (tcp, _) = listener.accept().unwrap();
            let outcome = match endpoint.accept(tcp, budget) {
                Ok(mut stream) => {
                    let mut head = Vec::new();
                    let mut chunk = [0_u8; 512];
                    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
                        match stream.read(&mut chunk) {
                            Ok(0) | Err(_) => break,
                            Ok(read) => head.extend_from_slice(&chunk[..read]),
                        }
                    }
                    let who = stream.peer().to_hex();
                    let body = who.clone();
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.flush();
                    stream.close();
                    Ok(who)
                }
                Err(error) => Err(error.to_string()),
            };
            let _ = sender.send(outcome);
        }
    });
    (address, receiver, handle)
}

fn request(
    pki: &TestPki,
    address: SocketAddr,
    identity: Option<&Identity>,
    alpn: &[u8],
    payload: &[u8],
) -> String {
    let Ok(mut stream) = open_stream(&pki.settings(address), identity, alpn) else {
        return String::new();
    };
    let _ = stream.write_all(payload).and_then(|()| stream.flush());
    let mut response = Vec::new();
    let _ = stream.read_to_end(&mut response);
    String::from_utf8_lossy(&response).into_owned()
}

const GET: &[u8] = b"GET /v1/hosts HTTP/1.1\r\nHost: hub\r\n\r\n";

#[test]
fn an_operator_certificate_is_accepted_and_the_peer_fingerprint_is_known() {
    let pki = TestPki::new();
    let directory = Arc::new(TestDirectory::default());
    let operator = pki.identity("op_alice_000001");
    directory.add(&operator, Role::Operator);
    let (address, outcomes, handle) =
        serve(endpoint(&pki, directory, Role::Operator), 1, Duration::from_secs(5));
    let response = request(&pki, address, Some(&operator), ALPN_HTTP, GET);
    assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
    assert!(response.ends_with(&operator.fingerprint().to_hex()), "{response}");
    assert_eq!(outcomes.recv().unwrap(), Ok(operator.fingerprint().to_hex()));
    handle.join().unwrap();
}

#[test]
fn a_certificate_of_the_wrong_role_or_state_is_refused_at_the_handshake() {
    let pki = TestPki::new();
    let directory = Arc::new(TestDirectory::default());
    let host = pki.identity("node-1");
    let revoked = pki.identity("op_bob_000002");
    let retired = pki.identity("op_carol_000003");
    let stranger = pki.identity("op_dave_000004");
    directory.add(&host, Role::Host);
    directory.add(&revoked, Role::Operator);
    directory.add(&retired, Role::Operator);
    directory.refuse(&revoked, CredentialRefusal::Revoked);
    directory.refuse(&retired, CredentialRefusal::Retired);
    let (address, outcomes, handle) =
        serve(endpoint(&pki, directory, Role::Operator), 4, Duration::from_secs(5));
    for identity in [&host, &revoked, &retired, &stranger] {
        let response = request(&pki, address, Some(identity), ALPN_HTTP, GET);
        assert_eq!(response, "", "{}", identity.info().host_id);
        assert!(outcomes.recv().unwrap().is_err());
    }
    handle.join().unwrap();
}

#[test]
fn a_client_without_a_certificate_or_with_another_protocol_is_refused() {
    let pki = TestPki::new();
    let directory = Arc::new(TestDirectory::default());
    let operator = pki.identity("op_alice_000001");
    directory.add(&operator, Role::Operator);
    let (address, outcomes, handle) =
        serve(endpoint(&pki, directory, Role::Operator), 3, Duration::from_secs(5));
    assert_eq!(request(&pki, address, None, ALPN_HTTP, GET), "");
    assert!(outcomes.recv().unwrap().is_err());
    assert_eq!(request(&pki, address, Some(&operator), b"h2", GET), "");
    assert!(outcomes.recv().unwrap().is_err());
    assert_eq!(request(&pki, address, Some(&operator), b"sysora/1", GET), "");
    assert!(outcomes.recv().unwrap().is_err());
    handle.join().unwrap();
}

#[test]
fn a_silent_or_half_open_client_is_cut_when_the_budget_ends() {
    let pki = TestPki::new();
    let directory = Arc::new(TestDirectory::default());
    let (address, outcomes, handle) =
        serve(endpoint(&pki, directory, Role::Operator), 2, Duration::from_millis(400));
    let started = Instant::now();
    let mut silent = TcpStream::connect(address).unwrap();
    silent.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let outcome = outcomes.recv().unwrap();
    assert!(outcome.is_err(), "{outcome:?}");
    assert!(started.elapsed() >= Duration::from_millis(350), "{:?}", started.elapsed());
    assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
    let mut byte = [0_u8; 1];
    assert!(matches!(silent.read(&mut byte), Ok(0) | Err(_)));

    let started = Instant::now();
    let mut partial = TcpStream::connect(address).unwrap();
    partial.write_all(&[0x16, 0x03, 0x01, 0x02, 0x00, 0x01]).unwrap();
    let outcome = outcomes.recv().unwrap();
    assert!(outcome.is_err(), "{outcome:?}");
    assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
    handle.join().unwrap();
}

#[test]
fn the_reply_survives_a_client_that_keeps_sending_after_the_server_has_answered() {
    let pki = TestPki::new();
    let directory = Arc::new(TestDirectory::default());
    let operator = pki.identity("op_alice_000001");
    directory.add(&operator, Role::Operator);
    let (address, outcomes, handle) =
        serve(endpoint(&pki, directory, Role::Operator), 1, Duration::from_secs(5));
    let mut payload = GET.to_vec();
    payload.extend(std::iter::repeat_n(b'x', 40 * 1024));
    let response = request(&pki, address, Some(&operator), ALPN_HTTP, &payload);
    assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
    assert!(outcomes.recv().unwrap().is_ok());
    handle.join().unwrap();
}

#[test]
fn a_stream_endpoint_reports_a_tls_failure_as_a_transport_error() {
    let pki = TestPki::new();
    let directory = Arc::new(TestDirectory::default());
    let endpoint = endpoint(&pki, directory, Role::Operator);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let client = thread::spawn(move || {
        let mut raw = TcpStream::connect(address).unwrap();
        raw.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        let mut sink = [0_u8; 64];
        let _ = raw.read(&mut sink);
    });
    let (tcp, _) = listener.accept().unwrap();
    let error = endpoint.accept(tcp, Duration::from_secs(2)).unwrap_err();
    assert!(matches!(error, TransportError::Tls(_) | TransportError::Closed), "{error}");
    client.join().unwrap();
}
