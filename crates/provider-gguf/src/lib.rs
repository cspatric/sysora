#![doc = include_str!("../README.md")]

mod binary;
mod config;
mod model;
mod provider;
mod runtime;
mod server;
mod supervisor;

pub use config::{
    DEFAULT_COOLDOWN, DEFAULT_STARTUP_TIMEOUT, DEFAULT_STOP_GRACE, GgufConfig, valid_digest,
};
pub use model::{digest_of, verify as verify_model};
pub use provider::GgufProvider;
