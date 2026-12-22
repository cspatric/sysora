#![doc = include_str!("../README.md")]

mod config;
mod ids;
mod provider;
mod stream;
mod wire;

pub use config::OllamaConfig;
pub use provider::OllamaProvider;
