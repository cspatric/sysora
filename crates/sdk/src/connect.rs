use std::io;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use rustix::io::Errno;
use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType, connect, socket_with};
use sysora_protocol::Limits as ProtocolLimits;
use sysora_transport::{ALPN_HTTP, ClientSettings, Fingerprint, Identity, open_stream};

use crate::error::SdkError;
use crate::limits::Limits;
use crate::wire::{self, Reply};

const CONNECT_RETRY: Duration = Duration::from_millis(5);
const SOCKET_AUTHORITY: &str = "sysora-hub";

#[derive(Debug, Clone)]
pub enum Target {
    Unix { socket: PathBuf },
    Remote { address: String, server_name: String, identity: Arc<Identity> },
}

fn open_unix(path: &Path, timeout: Duration) -> Result<UnixStream, SdkError> {
    let address = SocketAddrUnix::new(path)
        .map_err(|error| SdkError::Config(format!("the socket path cannot be used: {error}")))?;
    let descriptor = socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
        None,
    )
    .map_err(|error| SdkError::Connect(io::Error::from(error)))?;
    let deadline = Instant::now() + timeout;
    loop {
        match connect(&descriptor, &address) {
            Ok(()) => break,
            Err(Errno::AGAIN | Errno::INTR) => {
                if Instant::now() >= deadline {
                    return Err(SdkError::Timeout("connect"));
                }
                thread::sleep(CONNECT_RETRY);
            }
            Err(error) => return Err(SdkError::Connect(io::Error::from(error))),
        }
    }
    let stream = UnixStream::from(descriptor);
    stream.set_nonblocking(false).map_err(SdkError::Io)?;
    Ok(stream)
}

fn remote_settings(
    address: &str,
    server_name: &str,
    identity: &Identity,
    limits: &Limits,
) -> Result<ClientSettings, SdkError> {
    let pin = Fingerprint::from_hex(&identity.info().hub_pin).map_err(|error| {
        SdkError::Config(format!("the Hub pin in the identity is not usable: {error}"))
    })?;
    Ok(ClientSettings {
        address: address.to_owned(),
        server_name: server_name.to_owned(),
        pin,
        connect_timeout: limits.connect_timeout,
        io_timeout: limits.request_timeout,
        limits: ProtocolLimits::default(),
    })
}

impl Target {
    pub(crate) fn get(&self, target: &str, limits: &Limits) -> Result<Reply, SdkError> {
        match self {
            Self::Unix { socket } => {
                let mut stream = open_unix(socket, limits.connect_timeout)?;
                wire::get(&mut stream, target, SOCKET_AUTHORITY, limits)
            }
            Self::Remote { address, server_name, identity } => {
                let settings = remote_settings(address, server_name, identity, limits)?;
                let mut stream = open_stream(&settings, Some(identity), ALPN_HTTP).map_err(
                    |error| match error {
                        sysora_transport::TransportError::Io(io) => SdkError::Connect(io),
                        sysora_transport::TransportError::Timeout => SdkError::Timeout("connect"),
                        other => SdkError::Transport(other),
                    },
                )?;
                wire::get(&mut stream, target, server_name, limits)
            }
        }
    }
}
