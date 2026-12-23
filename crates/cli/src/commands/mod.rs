use std::io::{self, Write};

use sysora_telemetry::Timestamp;

use crate::args::{AgentCommand, Cli, Command, ConfigCommand, ModelsCommand};
use crate::{CliError, Context, Locations, Outcome, control, init, service};

mod completions;
mod config;
mod diagnose;
mod doctor;
#[cfg(feature = "coder")]
pub(crate) mod fix;
mod governance;
#[cfg(feature = "harness")]
pub(crate) mod harness;
mod health;
mod hub;
mod incidents;
mod models;
mod predict;
#[cfg(feature = "reasoner")]
pub(crate) mod reason;
mod redact;
mod replay;
mod run;
pub(crate) mod snapshot;
mod status;
mod trace;
mod version;

pub use models::InstallError;
#[cfg(feature = "sign")]
pub use models::SignError;
pub use predict::{PredictError, SelectError, SourceError};

#[allow(clippy::too_many_lines)]
pub fn execute(cli: Cli, out: &mut dyn Write, err: &mut dyn Write) -> Result<Outcome, CliError> {
    let Cli {
        config,
        #[cfg(feature = "intelligence")]
        providers,
        command,
    } = cli;
    let load = || Context::load(config.as_deref());
    match command {
        Command::Init(args) => init::execute(&args, config.as_deref(), out),
        Command::Version => version::execute(out),
        Command::Trace(args) => trace::execute(&args, out),
        Command::Completions(args) => completions::execute(&args, out),
        Command::Run => run::execute(load()?),
        Command::Agent { command: AgentCommand::Start } => {
            control::start(&load()?, &Locations::from_process(), out)
        }
        Command::Agent { command: AgentCommand::Stop(args) } | Command::Stop(args) => {
            control::stop(&load()?, &args, out)
        }
        Command::Service { command } => service::execute(&command, config.as_deref(), out),
        Command::Reload(args) => control::reload(&load()?, &args, out),
        Command::Snapshot(args) => snapshot::execute(&load()?.config, &args, out, err),
        Command::Status(args) => status::execute(&load()?.config, &args, out),
        Command::Incidents(args) => incidents::execute(&load()?.config, &args, out, err),
        Command::Diagnose(args) => diagnose::execute(&load()?.config, &args, out),
        Command::Health => health::execute(&load()?.config, err),
        Command::Doctor => doctor::execute(&load()?, out),
        Command::Config { command: ConfigCommand::Check } => {
            let outcome = config::check(&load()?, out)?;
            #[cfg(feature = "intelligence")]
            crate::providers::check(
                &crate::providers::env(providers.as_deref(), Timestamp::now()),
                out,
            )?;
            Ok(outcome)
        }
        #[cfg(feature = "intelligence")]
        Command::Config { command: ConfigCommand::Provider { command } } => {
            crate::providers::config_provider(
                &crate::providers::env(providers.as_deref(), Timestamp::now()),
                &command,
                out,
            )
        }
        #[cfg(feature = "intelligence")]
        Command::Config { command: ConfigCommand::Agent { command } } => {
            crate::providers::config_agent(
                &crate::providers::env(providers.as_deref(), Timestamp::now()),
                &command,
                out,
            )
        }
        #[cfg(feature = "intelligence")]
        Command::Provider { command: crate::providers::TestCommand::Test(args) } => {
            crate::providers::test(
                &crate::providers::env(providers.as_deref(), Timestamp::now()),
                &args,
                out,
            )
        }
        Command::Config { command: ConfigCommand::Show } => config::show(&load()?, out),
        Command::Config { command: ConfigCommand::Schema } => config::schema(out),
        Command::Models { command: ModelsCommand::List } => models::list(&load()?.config, out),
        Command::Models { command: ModelsCommand::Verify } => models::verify(&load()?.config, out),
        Command::Models { command: ModelsCommand::Install(args) } => {
            models::install(&load()?.config, &args, Timestamp::now(), out)
        }
        Command::Models { command: ModelsCommand::Pull(args) } => {
            models::pull(&load()?.config, &args, Timestamp::now(), out)
        }
        #[cfg(feature = "sign")]
        Command::Models { command: ModelsCommand::Keygen(args) } => models::keygen(&args, out),
        #[cfg(feature = "sign")]
        Command::Models { command: ModelsCommand::Sign(args) } => models::sign(&args, out),
        Command::Redact(args) => {
            redact::execute(&load()?.config, &args, &mut io::stdin().lock(), out, err)
        }
        Command::Hub { command } => hub::execute(command, config.as_deref(), out),
        #[cfg(feature = "code")]
        Command::Code { command } => crate::tooling::code::execute(command, out),
        #[cfg(feature = "sandbox")]
        Command::Sandbox { command } => crate::tooling::sandbox::execute(command, out),
        #[cfg(feature = "mcp")]
        Command::Mcp { command } => crate::tooling::mcp::execute(command, config.as_deref(), out),
        #[cfg(feature = "coder")]
        Command::Fix(args) => fix::execute(&args, config.as_deref(), providers.as_deref(), out),
        Command::Replay(args) => replay::execute(&load()?.config, &args, out, err),
        Command::Predict(args) => predict::execute(&load()?.config, &args, out, err),
        #[cfg(feature = "harness")]
        Command::Audit { command } => harness::audit(&command, &Locations::from_process(), out),
        #[cfg(feature = "harness")]
        Command::Policy { command } => harness::policy(&command, &Locations::from_process(), out),
        #[cfg(feature = "harness")]
        Command::Action { command } => harness::action(&command, &Locations::from_process(), out),
        #[cfg(feature = "harness")]
        Command::Session { command } => harness::session(&command, &Locations::from_process(), out),
        #[cfg(feature = "reasoner")]
        Command::Reason(args) => {
            reason::execute(&args, config.as_deref(), providers.as_deref(), out)
        }
    }
}
