use std::io::Write;
use std::path::Path;

use crate::args::HubCommand;
use crate::{CliError, Outcome};

#[cfg(feature = "hub")]
mod console;
#[cfg(feature = "uplink")]
mod join;
#[cfg(feature = "hub")]
mod server;

#[cfg(all(feature = "hub", feature = "reasoner"))]
pub(crate) fn case_content(
    client: &crate::args::HubClientArgs,
    tenant: &str,
    host: &str,
    id: &str,
) -> Result<serde_json::Value, CliError> {
    server::case_content(client, tenant, host, id)
}

pub(crate) fn execute(
    command: HubCommand,
    config: Option<&Path>,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    match command {
        HubCommand::Join(args) => join_command(&args, config, out),
        other => server_command(other, out),
    }
}

#[cfg(feature = "uplink")]
fn join_command(
    args: &crate::args::HubJoinArgs,
    config: Option<&Path>,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    join::execute(args, config, out)
}

#[cfg(not(feature = "uplink"))]
fn join_command(
    _args: &crate::args::HubJoinArgs,
    _config: Option<&Path>,
    _out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    Err(CliError::FeatureDisabled("uplink"))
}

#[cfg(feature = "hub")]
fn server_command(command: HubCommand, out: &mut dyn Write) -> Result<Outcome, CliError> {
    server::execute(command, out)
}

#[cfg(not(feature = "hub"))]
fn server_command(_command: HubCommand, _out: &mut dyn Write) -> Result<Outcome, CliError> {
    Err(CliError::FeatureDisabled("hub"))
}
