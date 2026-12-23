#![doc = include_str!("../README.md")]

mod config;
mod provider;
mod stream;
mod wire;

pub use config::{AnthropicConfig, DEFAULT_ENDPOINT, DEFAULT_VERSION};
pub use provider::AnthropicProvider;
