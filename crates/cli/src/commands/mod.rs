use std::io::Write;

use crate::args::{Cli, Command, ConfigCommand, ModelsCommand};
use crate::{CliError, Context, Outcome};

mod config;
mod doctor;
mod health;
mod models;
mod replay;
mod run;
pub(crate) mod snapshot;
mod status;
mod trace;
mod version;

pub fn execute(cli: Cli, out: &mut dyn Write, err: &mut dyn Write) -> Result<Outcome, CliError> {
    if matches!(cli.command, Command::Version) {
        return version::execute(out);
    }
    let context = Context::load(cli.config.as_deref())?;
    match cli.command {
        Command::Run => run::execute(context.config),
        Command::Snapshot(args) => snapshot::execute(&context.config, &args, out, err),
        Command::Status(args) => status::execute(&context.config, &args, out),
        Command::Health => health::execute(&context.config, err),
        Command::Doctor => doctor::execute(&context, out),
        Command::Config { command: ConfigCommand::Check } => config::check(&context, out),
        Command::Config { command: ConfigCommand::Show } => config::show(&context, out),
        Command::Models { command: ModelsCommand::List } => models::list(&context.config, out),
        Command::Models { command: ModelsCommand::Verify } => models::verify(&context.config, out),
        Command::Replay(args) => replay::execute(&context.config, &args, out, err),
        Command::Trace(args) => trace::execute(&args, out),
        Command::Version => version::execute(out),
    }
}
