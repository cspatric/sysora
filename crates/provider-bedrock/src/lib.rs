#![doc = include_str!("../README.md")]

mod config;
mod provider;
pub mod sigv4;
mod wire;

pub use config::{BedrockConfig, SERVICE, valid_region};
pub use provider::BedrockProvider;
