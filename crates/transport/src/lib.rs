#![doc = include_str!("../README.md")]

mod channel;
mod client;
mod error;
mod fingerprint;
mod pki;
mod server;
mod tls;

#[cfg(feature = "testing")]
pub use tls::client_config;

#[cfg(feature = "testing")]
pub mod fault;
#[cfg(feature = "testing")]
pub mod memory;
#[cfg(feature = "testing")]
pub mod proxy;

pub use channel::{Link, StreamLink, Wire};
pub use client::{
    ClientLink, ClientSettings, ClientStream, connect, enroll, open_session, open_stream, renew,
};
pub use error::TransportError;
pub use fingerprint::{Fingerprint, FingerprintError};
pub use pki::{
    ClientKey, EnrollmentToken, Identity, IdentityInfo, TokenError, enrollment_transcript,
    renewal_transcript, verify_signature,
};
pub use server::{
    ALPN_HTTP, Accepted, Credential, CredentialDirectory, CredentialRefusal, Endpoint, Role,
    SecureStream, ServerIdentity, ServerLink, StreamEndpoint,
};
