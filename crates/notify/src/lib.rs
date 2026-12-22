#![doc = include_str!("../README.md")]

mod channel;
mod error;
mod event;
mod limiter;
mod notifier;
mod render;
mod retry;
mod sender;
mod settings;
mod time;
mod tracker;

pub use channel::{ChannelStats, Counters, Outcome};
pub use error::NotifyError;
pub use event::{Event, Level, Transition};
pub use notifier::{Notifier, Offered, TestReport};
pub use render::SCHEMA;
pub use sender::MAX_REPLY_BYTES;
pub use settings::{
    ChannelKind, ChannelSettings, MAX_CHANNELS, MAX_QUEUE, MAX_RATE, MAX_RETRIES, NotifySettings,
};
pub use sysora_secret::Resolver;
