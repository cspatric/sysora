use std::fmt;
use std::io::Write;
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::Acceptor;
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use sysora_protocol::{ALPN_ENROLL, ALPN_SESSION, Limits};

use crate::channel::StreamLink;
use crate::error::TransportError;
use crate::fingerprint::Fingerprint;
use crate::tls::{enroll_server_config, session_server_config};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    Host,
    Operator,
}

impl Role {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Role::Host => "host",
            Role::Operator => "operator",
        }
    }

    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "host" => Some(Role::Host),
            "operator" => Some(Role::Operator),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credential {
    pub tenant: String,
    pub host_id: String,
    pub role: Role,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialRefusal {
    Unknown,
    Revoked,
    Retired,
}

pub trait CredentialDirectory: Send + Sync + fmt::Debug {
    fn lookup(&self, fingerprint: &Fingerprint) -> Result<Credential, CredentialRefusal>;
}

pub struct ServerIdentity {
    pub chain: Vec<CertificateDer<'static>>,
    pub key: PrivateKeyDer<'static>,
}

impl fmt::Debug for ServerIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerIdentity")
            .field("certificates", &self.chain.len())
            .field("key", &"<withheld>")
            .finish()
    }
}

pub type ServerLink = StreamLink<StreamOwned<ServerConnection, TcpStream>>;

pub enum Accepted {
    Session(ServerLink),
    Enroll(ServerLink),
}

impl fmt::Debug for Accepted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Accepted::Session(_) => f.write_str("Accepted::Session"),
            Accepted::Enroll(_) => f.write_str("Accepted::Enroll"),
        }
    }
}

pub struct Endpoint {
    session: Arc<ServerConfig>,
    enroll: Option<Arc<ServerConfig>>,
    limits: Limits,
}

impl fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Endpoint")
            .field("enrollment", &self.enroll.is_some())
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

impl Endpoint {
    pub fn new(
        identity: &ServerIdentity,
        ca: &CertificateDer<'static>,
        directory: Arc<dyn CredentialDirectory>,
        role: Role,
        enrollment: bool,
        limits: Limits,
    ) -> Result<Self, TransportError> {
        let session = session_server_config(
            identity.chain.clone(),
            identity.key.clone_key(),
            ca,
            directory,
            role,
        )?;
        let enroll = if enrollment {
            Some(enroll_server_config(identity.chain.clone(), identity.key.clone_key())?)
        } else {
            None
        };
        Ok(Self { session, enroll, limits })
    }

    pub fn accept(
        &self,
        mut tcp: TcpStream,
        io_timeout: Duration,
    ) -> Result<Accepted, TransportError> {
        tcp.set_read_timeout(Some(io_timeout))?;
        tcp.set_write_timeout(Some(io_timeout))?;
        tcp.set_nodelay(true)?;
        let mut acceptor = Acceptor::default();
        let started = Instant::now();
        let accepted = loop {
            if started.elapsed() > io_timeout.saturating_mul(2) {
                return Err(TransportError::Timeout);
            }
            if acceptor.read_tls(&mut tcp)? == 0 {
                return Err(TransportError::Closed);
            }
            match acceptor.accept() {
                Ok(Some(accepted)) => break accepted,
                Ok(None) => {}
                Err((error, mut alert)) => {
                    let _ = alert.write_all(&mut tcp);
                    let _ = tcp.flush();
                    return Err(TransportError::Tls(error.to_string()));
                }
            }
        };
        let wants_enrollment = accepted
            .client_hello()
            .alpn()
            .is_some_and(|mut protocols| protocols.any(|protocol| protocol == ALPN_ENROLL));
        let wants_session = accepted
            .client_hello()
            .alpn()
            .is_some_and(|mut protocols| protocols.any(|protocol| protocol == ALPN_SESSION));
        let (config, enrollment) = match (wants_session, wants_enrollment, &self.enroll) {
            (true, _, _) => (Arc::clone(&self.session), false),
            (false, true, Some(config)) => (Arc::clone(config), true),
            _ => {
                return Err(TransportError::Refused(
                    "the client offered no protocol this endpoint serves".to_owned(),
                ));
            }
        };
        let connection = accepted.into_connection(config).map_err(|(error, mut alert)| {
            let _ = alert.write_all(&mut tcp);
            let _ = tcp.flush();
            TransportError::Tls(error.to_string())
        })?;
        let link = StreamLink::new(StreamOwned::new(connection, tcp), self.limits);
        Ok(if enrollment { Accepted::Enroll(link) } else { Accepted::Session(link) })
    }
}
