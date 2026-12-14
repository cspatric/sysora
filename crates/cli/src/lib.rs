#![doc = include_str!("../README.md")]

mod args;
mod commands;
mod context;
mod error;
mod init;
mod locations;
mod logging;
mod outcome;
mod render;
mod welcome;

#[cfg(test)]
mod testing;

pub use args::{
    Cli, Command, ConfigCommand, Format, FormatArgs, InitArgs, ModelsCommand, SinkChoice,
    SnapshotArgs,
};
pub use commands::execute;
pub use context::{ConfigSource, Context, DEFAULT_CONFIG_PATH};
pub use error::{CliError, report};
pub use init::SetupError;
pub use locations::Locations;
pub use outcome::Outcome;
pub use welcome::welcome;
