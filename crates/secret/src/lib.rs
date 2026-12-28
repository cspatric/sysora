#![doc = include_str!("../README.md")]

mod error;
mod harden;
mod redact;
mod reference;
mod resolver;
mod secret;
mod store;

pub use error::{HardenError, ReferenceError, SecretError};
pub use harden::{harden_process, is_hardened};
pub use redact::{REDACTED, Redactor};
pub use reference::SecretRef;
pub use resolver::Resolver;
pub use secret::{MAX_SECRET_BYTES, Secret};
pub use store::SecretStore;
