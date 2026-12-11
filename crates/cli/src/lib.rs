#![doc = include_str!("../README.md")]

mod args;
mod context;
mod error;
mod logging;
mod outcome;
mod render;

pub use args::{Cli, Command, ConfigCommand, Format, FormatArgs, ModelsCommand, SnapshotArgs};
pub use context::{ConfigSource, Context, DEFAULT_CONFIG_PATH};
pub use error::{CliError, report};
pub use outcome::Outcome;
