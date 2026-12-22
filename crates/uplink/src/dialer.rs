use std::time::Duration;

use sysora_protocol::{ALPN_SESSION, Limits};
use sysora_transport::{ClientSettings, Fingerprint, Identity, Link, TransportError, connect};

pub trait Dialer: Send {
    fn dial(&mut self, identity: &Identity) -> Result<Box<dyn Link>, TransportError>;
}

#[derive(Debug, Clone)]
pub struct TlsDialer {
    address: String,
    server_name: String,
    connect_timeout: Duration,
    io_timeout: Duration,
    limits: Limits,
}

impl TlsDialer {
    #[must_use]
    pub fn new(
        address: &str,
        server_name: &str,
        connect_timeout: Duration,
        io_timeout: Duration,
        limits: Limits,
    ) -> Self {
        Self {
            address: address.to_owned(),
            server_name: server_name.to_owned(),
            connect_timeout,
            io_timeout,
            limits,
        }
    }
}

impl Dialer for TlsDialer {
    fn dial(&mut self, identity: &Identity) -> Result<Box<dyn Link>, TransportError> {
        let pin = Fingerprint::from_hex(&identity.info().hub_pin)
            .map_err(|error| TransportError::Config(format!("the stored Hub pin: {error}")))?;
        let settings = ClientSettings {
            address: self.address.clone(),
            server_name: self.server_name.clone(),
            pin,
            connect_timeout: self.connect_timeout,
            io_timeout: self.io_timeout,
            limits: self.limits,
        };
        Ok(Box::new(connect(&settings, Some(identity), ALPN_SESSION)?))
    }
}
