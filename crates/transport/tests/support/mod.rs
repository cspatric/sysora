#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose, SanType,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sysora_protocol::{Hello, Limits, Message, Welcome};
use sysora_transport::{
    Accepted, ClientKey, ClientSettings, Credential, CredentialDirectory, CredentialRefusal,
    Endpoint, Fingerprint, Identity, IdentityInfo, Link, Role, ServerIdentity, TransportError,
};

struct RawKey(Vec<u8>);

impl rcgen::PublicKeyData for RawKey {
    fn der_bytes(&self) -> &[u8] {
        &self.0
    }

    fn algorithm(&self) -> &'static rcgen::SignatureAlgorithm {
        &rcgen::PKCS_ECDSA_P256_SHA256
    }
}

pub struct TestPki {
    pub ca_der: CertificateDer<'static>,
    pub ca_pin: Fingerprint,
    issuer: Issuer<'static, KeyPair>,
    server_chain: Vec<CertificateDer<'static>>,
    server_key: Vec<u8>,
}

impl TestPki {
    pub fn new() -> Self {
        let ca_key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.distinguished_name.push(DnType::CommonName, "Test Hub CA");
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let ca = params.self_signed(&ca_key).unwrap();
        let ca_der = ca.der().clone();
        let issuer = Issuer::new(params, ca_key);
        let server_key = KeyPair::generate().unwrap();
        let mut server_params = CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
        server_params.subject_alt_names.push(SanType::IpAddress(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        server_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let server = server_params.signed_by(&server_key, &issuer).unwrap();
        Self {
            ca_pin: Fingerprint::of(ca_der.as_ref()),
            server_chain: vec![server.der().clone(), ca_der.clone()],
            server_key: server_key.serialize_der(),
            ca_der,
            issuer,
        }
    }

    pub fn server_identity(&self) -> ServerIdentity {
        ServerIdentity {
            chain: self.server_chain.clone(),
            key: PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.server_key.clone())),
        }
    }

    pub fn certificate_for(&self, key: &ClientKey, common_name: &str) -> Vec<u8> {
        let pair = KeyPair::try_from(key.pkcs8()).unwrap();
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.distinguished_name.push(DnType::CommonName, common_name);
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        params.signed_by(&pair, &self.issuer).unwrap().der().to_vec()
    }

    pub fn certificate_from_public(&self, public_key: &[u8], common_name: &str) -> Vec<u8> {
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.distinguished_name.push(DnType::CommonName, common_name);
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        params.signed_by(&RawKey(public_key.to_vec()), &self.issuer).unwrap().der().to_vec()
    }

    pub fn identity(&self, common_name: &str) -> Identity {
        let key = ClientKey::generate().unwrap();
        let certificate = self.certificate_for(&key, common_name);
        let info = IdentityInfo {
            host_id: common_name.to_owned(),
            tenant: "acme".to_owned(),
            hub_pin: self.ca_pin.to_hex(),
            not_after_ms: u64::MAX,
            renew_after_ms: u64::MAX,
        };
        Identity::new(info, key, certificate)
    }

    pub fn endpoint(
        &self,
        directory: Arc<dyn CredentialDirectory>,
        role: Role,
        enrollment: bool,
    ) -> Arc<Endpoint> {
        Arc::new(
            Endpoint::new(
                &self.server_identity(),
                &self.ca_der,
                directory,
                role,
                enrollment,
                Limits::default(),
            )
            .unwrap(),
        )
    }

    pub fn settings(&self, address: SocketAddr) -> ClientSettings {
        ClientSettings {
            address: address.to_string(),
            server_name: "localhost".to_owned(),
            pin: self.ca_pin,
            connect_timeout: Duration::from_secs(5),
            io_timeout: Duration::from_secs(5),
            limits: Limits::default(),
        }
    }
}

#[derive(Debug, Default)]
pub struct TestDirectory {
    entries: Mutex<HashMap<Fingerprint, (Credential, Option<CredentialRefusal>)>>,
}

impl TestDirectory {
    pub fn add(&self, identity: &Identity, role: Role) {
        let credential = Credential {
            tenant: identity.info().tenant.clone(),
            host_id: identity.info().host_id.clone(),
            role,
        };
        self.entries.lock().unwrap().insert(identity.fingerprint(), (credential, None));
    }

    pub fn add_credential(
        &self,
        fingerprint: Fingerprint,
        tenant: &str,
        host_id: &str,
        role: Role,
    ) {
        let credential =
            Credential { tenant: tenant.to_owned(), host_id: host_id.to_owned(), role };
        self.entries.lock().unwrap().insert(fingerprint, (credential, None));
    }

    pub fn refuse(&self, identity: &Identity, refusal: CredentialRefusal) {
        if let Some(entry) = self.entries.lock().unwrap().get_mut(&identity.fingerprint()) {
            entry.1 = Some(refusal);
        }
    }
}

impl CredentialDirectory for TestDirectory {
    fn lookup(&self, fingerprint: &Fingerprint) -> Result<Credential, CredentialRefusal> {
        match self.entries.lock().unwrap().get(fingerprint) {
            None => Err(CredentialRefusal::Unknown),
            Some((_, Some(refusal))) => Err(*refusal),
            Some((credential, None)) => Ok(credential.clone()),
        }
    }
}

pub type Outcome = Result<String, String>;

pub fn serve_sessions(
    endpoint: Arc<Endpoint>,
    connections: usize,
) -> (SocketAddr, Receiver<Outcome>, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (sender, receiver) = mpsc::channel();
    let handle = thread::spawn(move || {
        for _ in 0..connections {
            let (tcp, _) = listener.accept().unwrap();
            let outcome = match endpoint.accept(tcp, Duration::from_secs(5)) {
                Ok(Accepted::Session(mut link)) => match link.receive(Some(Duration::from_secs(5)))
                {
                    Ok(Message::Hello(hello)) => {
                        let welcome = Welcome {
                            protocol: 1,
                            session_id: 5,
                            limits: Limits::default(),
                            window: 2,
                            ..Welcome::default()
                        };
                        let sent = link.send(&Message::Welcome(welcome));
                        let who = link.peer_fingerprint().map(|f| f.to_hex()).unwrap_or_default();
                        match sent {
                            Ok(()) => {
                                thread::sleep(Duration::from_millis(100));
                                link.close();
                                Ok(format!("session {} {who}", hello.boot_id))
                            }
                            Err(error) => Err(format!("send failed: {error}")),
                        }
                    }
                    Ok(other) => Err(format!("unexpected {}", other.frame_type().name())),
                    Err(error) => Err(format!("receive failed: {error}")),
                },
                Ok(Accepted::Enroll(_)) => Ok("enroll".to_owned()),
                Err(error) => Err(format!("accept failed: {error}")),
            };
            let _ = sender.send(outcome);
        }
    });
    (address, receiver, handle)
}

pub fn hello(boot_id: &str) -> Hello {
    Hello {
        protocol_min: 1,
        protocol_max: 1,
        agent_version: "0.0.0-test".to_owned(),
        boot_id: boot_id.to_owned(),
        ..Hello::default()
    }
}

pub fn expect_error(result: Result<Welcome, TransportError>) -> TransportError {
    match result {
        Ok(_) => panic!("the session was accepted"),
        Err(error) => error,
    }
}

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(bound.max(1)).unwrap()).unwrap()
    }

    pub fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len).map(|_| u8::try_from(self.next() & 0xff).unwrap()).collect()
    }
}
