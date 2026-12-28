use std::io::Write;
use std::path::Path;

use crate::{CliError, Locations, Outcome};

pub(crate) mod args;
mod eval;
mod run;
mod source;

pub(crate) use args::ReasonCommand;
use args::ReasonSubcommand;

pub(crate) fn fail(message: impl std::fmt::Display) -> CliError {
    CliError::Reasoner(message.to_string())
}

pub fn execute(
    command: &ReasonCommand,
    config: Option<&Path>,
    providers: Option<&Path>,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    match &command.subcommand {
        Some(ReasonSubcommand::Eval(args)) => eval::execute(args, providers, out),
        None => run::execute(&command.run, config, providers, &Locations::from_process(), out),
    }
}
