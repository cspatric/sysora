#![doc = include_str!("../README.md")]

mod auth;
mod call;
mod connection;
mod decode;
mod encode;
mod error;
#[cfg(any(test, feature = "fake"))]
pub mod fake;
mod message;
mod policy;
mod signature;
pub mod systemd;
mod value;

pub use connection::{Connection, ConnectionSettings};
pub use decode::{Decoder, Endian, MAX_ARRAY_BYTES, MAX_VALUE_NODES};
pub use encode::Encoder;
pub use error::DbusError;
pub use message::{Call, Message, MessageKind, Reply};
pub use policy::{ensure_read_only, read_only_methods};
pub use signature::{Type, parse_signature, parse_single};
pub use value::Value;
