use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use rustls::pki_types::ServerName;
use rustls::{ClientConnection, StreamOwned};
use sysora_protocol::{ALPN_ENROLL, EnrollRequest, Hello, Limits, Message, RenewRequest, Welcome};

use crate::channel::{Link, StreamLink};
use crate::error::TransportError;
use crate::fingerprint::Fingerprint;
use crate::pki::{
    ClientKey, EnrollmentToken, Identity, IdentityInfo, enrollment_transcript, renewal_transcript,
};
use crate::tls::client_config;

#[derive(Debug, Clone)]
pub struct ClientSettings {
    pub address: String,
    pub server_name: String,
    pub pin: Fingerprint,
    pub connect_timeout: Duration,
    pub io_timeout: Duration,
    pub limits: Limits,
}

pub type ClientStream = StreamOwned<ClientConnection, TcpStream>;

pub type ClientLink = StreamLink<ClientStream>;

pub fn connect(
    settings: &ClientSettings,
    identity: Option<&Identity>,
    alpn: &[u8],
) -> Result<ClientLink, TransportError> {
    Ok(StreamLink::new(open_stream(settings, identity, alpn)?, settings.limits))
}

pub fn open_stream(
    settings: &ClientSettings,
    identity: Option<&Identity>,
    alpn: &[u8],
) -> Result<ClientStream, TransportError> {
    let config = client_config(settings.pin, identity, alpn)?;
    let name = ServerName::try_from(settings.server_name.clone()).map_err(|_| {
        TransportError::Config(format!("`{}` is not a valid server name", settings.server_name))
    })?;
    let mut last_error = None;
    let mut stream = None;
    for address in settings.address.to_socket_addrs()? {
        match TcpStream::connect_timeout(&address, settings.connect_timeout) {
            Ok(tcp) => {
                stream = Some(tcp);
                break;
            }
            Err(error) => last_error = Some(error),
        }
    }
    let tcp = match (stream, last_error) {
        (Some(tcp), _) => tcp,
        (None, Some(error)) => return Err(error.into()),
        (None, None) => {
            return Err(TransportError::Config(format!(
                "`{}` does not resolve to any address",
                settings.address
            )));
        }
    };
    tcp.set_read_timeout(Some(settings.io_timeout))?;
    tcp.set_write_timeout(Some(settings.io_timeout))?;
    tcp.set_nodelay(true)?;
    let connection = ClientConnection::new(config, name)?;
    Ok(StreamOwned::new(connection, tcp))
}

pub fn open_session(
    link: &mut dyn Link,
    hello: Hello,
    timeout: Duration,
    ceiling: &Limits,
) -> Result<Welcome, TransportError> {
    link.send(&Message::Hello(hello))?;
    match link.receive(Some(timeout))? {
        Message::Welcome(mut welcome) => {
            welcome.limits.validate().map_err(|error| {
                TransportError::Protocol(format!("the Hub announced unusable limits: {error}"))
            })?;
            welcome.limits = welcome.limits.clamp_to(*ceiling);
            if welcome.limits.validate().is_err() {
                return Err(TransportError::Protocol(
                    "the Hub limits do not fit this agent's ceiling".to_owned(),
                ));
            }
            link.set_limits(welcome.limits);
            Ok(welcome)
        }
        Message::Error(frame) => Err(TransportError::Peer(frame)),
        other => Err(TransportError::Unexpected {
            expected: "welcome",
            received: other.frame_type().name(),
        }),
    }
}

pub fn enroll(
    settings: &ClientSettings,
    token: &EnrollmentToken,
    agent_version: &str,
    display_name: &str,
) -> Result<Identity, TransportError> {
    let mut settings = settings.clone();
    settings.pin = token.pin();
    let mut link = connect(&settings, None, ALPN_ENROLL)?;
    let key = ClientKey::generate()?;
    let transcript = enrollment_transcript(&token.secret_hash(), &token.pin(), key.public_key());
    let request = EnrollRequest {
        token: token.secret().to_vec(),
        public_key: key.public_key().to_vec(),
        proof: key.sign(&transcript)?,
        agent_version: agent_version.to_owned(),
        display_name: display_name.to_owned(),
    };
    link.send(&Message::EnrollRequest(request))?;
    let reply = link.receive(Some(settings.io_timeout));
    link.close();
    match reply? {
        Message::EnrollResponse(response) => {
            let info = IdentityInfo {
                host_id: response.host_id,
                tenant: response.tenant,
                hub_pin: token.pin().to_hex(),
                not_after_ms: response.not_after_ms,
                renew_after_ms: response.renew_after_ms,
            };
            Ok(Identity::new(info, key, response.certificate))
        }
        Message::Error(frame) => Err(TransportError::Peer(frame)),
        other => Err(TransportError::Unexpected {
            expected: "enroll response",
            received: other.frame_type().name(),
        }),
    }
}

pub fn renew(
    link: &mut dyn Link,
    identity: &Identity,
    session_id: u64,
    timeout: Duration,
) -> Result<Identity, TransportError> {
    let pin = Fingerprint::from_hex(&identity.info().hub_pin)
        .map_err(|error| TransportError::Config(format!("the stored Hub pin: {error}")))?;
    let key = ClientKey::generate()?;
    let transcript = renewal_transcript(session_id, &pin, key.public_key());
    let request =
        RenewRequest { public_key: key.public_key().to_vec(), proof: key.sign(&transcript)? };
    link.send(&Message::RenewRequest(request))?;
    match link.receive(Some(timeout))? {
        Message::RenewResponse(response) => {
            let info = IdentityInfo {
                not_after_ms: response.not_after_ms,
                renew_after_ms: response.renew_after_ms,
                ..identity.info().clone()
            };
            Ok(Identity::new(info, key, response.certificate))
        }
        Message::Error(frame) => Err(TransportError::Peer(frame)),
        other => Err(TransportError::Unexpected {
            expected: "renew response",
            received: other.frame_type().name(),
        }),
    }
}
