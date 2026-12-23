#![doc = include_str!("../README.md")]

mod error;
mod gate;
mod html;
mod http;
mod route;
mod server;
mod settings;
mod style;
mod text;
mod upstream;
mod view;

pub use error::ConsoleError;
pub use server::Console;
pub use settings::{
    ConsoleSettings, DEFAULT_LISTEN, HARD_MAX_CONNECTIONS, HARD_MAX_HEAD_BYTES,
    HARD_MAX_HOSTS_PER_PAGE, HARD_MAX_INCIDENTS_PER_PAGE, HARD_MAX_PER_ADDRESS, HARD_MAX_TIMEOUT,
    HARD_MAX_UPSTREAM, Limits, Listen, MIN_HEAD_BYTES,
};
