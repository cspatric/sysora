use std::io::Write;
use std::path::Path;

use crate::{CliError, Locations, Outcome};

pub(crate) mod args;
mod run;
mod source;

pub(crate) use args::ReasonArgs;

pub(crate) fn fail(message: impl std::fmt::Display) -> CliError {
    CliError::Reasoner(message.to_string())
}

pub fn execute(
    args: &ReasonArgs,
    config: Option<&Path>,
    providers: Option<&Path>,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    run::execute(args, config, providers, &Locations::from_process(), out)
}
