#![doc = include_str!("../README.md")]

mod edit;
mod error;
mod factory;
mod file;
mod report;
mod schema;
mod validate;

pub use error::ConfigError;
pub use factory::{BuildFailure, DEFAULT_OLLAMA_ENDPOINT, PROBE_ROLE, declared};
pub use file::SECRET_KEYS;
pub use report::{Check, GateLine, TestReport, run as run_test};
pub use schema::{AgentEntry, Capabilities, Kind, ProviderEntry, ProvidersFile};
pub use sysora_provider_gguf::digest_of;
pub use validate::{MAX_NAME, limits_of, valid_name};
