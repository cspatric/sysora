use std::io::Write;
use std::path::Path;

use crate::{CliError, Locations, Outcome};

pub(crate) mod args;
mod common;
mod eval;
mod run;
mod source;

pub(crate) use args::FixCommand;
use args::FixSubcommand;

pub(crate) fn fail(message: impl std::fmt::Display) -> CliError {
    CliError::Coder(message.to_string())
}

pub fn execute(
    command: &FixCommand,
    config: Option<&Path>,
    providers: Option<&Path>,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let locations = Locations::from_process();
    match &command.subcommand {
        Some(FixSubcommand::Eval(args)) => eval::execute(args, config, providers, &locations, out),
        None => run::execute(&command.run, config, providers, &locations, out),
    }
}
