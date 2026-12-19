#![doc = include_str!("../README.md")]

mod args;
mod backup;
mod commands;
mod context;
mod control;
mod error;
mod history;
mod init;
mod locations;
mod logging;
mod outcome;
mod process;
mod render;
mod welcome;

#[cfg(test)]
mod testing;

pub use args::{
    AgentCommand, Cli, Command, CompletionsArgs, ConfigCommand, DiagnoseArgs, Format, FormatArgs,
    IncidentsArgs, InitArgs, InstallArgs, ModelsCommand, RedactArgs, SinkChoice, SnapshotArgs,
    StopArgs,
};
pub use commands::{InstallError, execute};
pub use context::{ConfigSource, Context, DEFAULT_CONFIG_PATH};
pub use control::ControlError;
pub use error::{CliError, report};
pub use history::RecordsError;
pub use init::SetupError;
pub use locations::Locations;
pub use outcome::Outcome;
pub use welcome::welcome;
