#![doc = include_str!("../README.md")]

mod config;
mod provider;
mod stream;
mod wire;

pub use config::{OpenAiConfig, TokenField};
pub use provider::OpenAiProvider;
