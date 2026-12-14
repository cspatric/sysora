use std::io::Write;

use crate::args::{Cli, Command, ConfigCommand, ModelsCommand};
use crate::{CliError, Context, Outcome, init};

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
    let Cli { config, command } = cli;
    let load = || Context::load(config.as_deref());
    match command {
        Command::Init(args) => init::execute(&args, config.as_deref(), out),
        Command::Version => version::execute(out),
        Command::Trace(args) => trace::execute(&args, out),
        Command::Run => run::execute(load()?.config),
        Command::Snapshot(args) => snapshot::execute(&load()?.config, &args, out, err),
        Command::Status(args) => status::execute(&load()?.config, &args, out),
        Command::Health => health::execute(&load()?.config, err),
        Command::Doctor => doctor::execute(&load()?, out),
        Command::Config { command: ConfigCommand::Check } => config::check(&load()?, out),
        Command::Config { command: ConfigCommand::Show } => config::show(&load()?, out),
        Command::Models { command: ModelsCommand::List } => models::list(&load()?.config, out),
        Command::Models { command: ModelsCommand::Verify } => models::verify(&load()?.config, out),
        Command::Replay(args) => replay::execute(&load()?.config, &args, out, err),
    }
}
