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
mod logrotate;
mod outcome;
mod process;
#[cfg(feature = "intelligence")]
mod providers;
mod render;
mod service;
mod tooling;
mod welcome;

#[cfg(test)]
mod testing;

pub use args::{
    AgentCommand, Cli, Command, CompletionsArgs, ConfigCommand, DiagnoseArgs, Format, FormatArgs,
    HubAgentStatusArgs, HubCaseArgs, HubClientArgs, HubCommand, HubConsoleArgs, HubEnrollArgs,
    HubIncidentsArgs, HubJoinArgs, HubNotifyArgs, HubNotifyCommand, HubNotifyTestArgs, HubOtelArgs,
    HubOtelCommand, HubOtelTestArgs, HubRevokeArgs, HubRole, HubStartArgs, HubTenantArgs,
    IncidentsArgs, InitArgs, InstallArgs, MethodChoice, ModelsCommand, PredictArgs, RedactArgs,
    ReloadArgs, ServiceCommand, ServiceInstallArgs, ServiceUninstallArgs, SinkChoice, SnapshotArgs,
    StopArgs,
};
#[cfg(feature = "sign")]
pub use commands::SignError;
pub use commands::{InstallError, PredictError, SelectError, SourceError, execute};
pub use context::{ConfigSource, Context, DEFAULT_CONFIG_PATH};
pub use control::ControlError;
pub use error::{CliError, report};
pub use history::RecordsError;
pub use init::SetupError;
pub use locations::Locations;
pub use outcome::Outcome;
#[cfg(feature = "intelligence")]
pub use providers::{AgentRoleCommand, ProviderCommand};
pub use service::ServiceError;
#[cfg(feature = "code")]
pub use tooling::CodeCommand;
#[cfg(feature = "mcp")]
pub use tooling::McpCommand;
pub use tooling::ToolingError;
#[cfg(feature = "sandbox")]
pub use tooling::{SandboxCommand, helper_dispatch};
pub use welcome::welcome;
