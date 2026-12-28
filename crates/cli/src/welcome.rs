use std::ffi::OsString;
use std::io::Write;

use clap::CommandFactory;
use sysora_prompt::{Choice, Prompter, Select, SystemTerminal, Terminal};

use crate::args::{Cli, Command, InitArgs};
use crate::init::{Session, TAGLINE, configure, open_terminal, settle};
use crate::locations::Locations;
use crate::{CliError, Outcome, commands};

const SET_UP: usize = 0;
const CHECK: usize = 1;
const COMMANDS: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    Finished(Outcome),
    Doctor,
    Commands,
}

pub fn welcome(
    arguments: &[OsString],
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Option<Result<Outcome, CliError>> {
    let locations = Locations::from_process();
    let pointed = std::env::var_os("SYSORA_CONFIG").is_some();
    let first_run = !pointed && !locations.config_candidates().iter().any(|path| path.is_file());
    should_greet(arguments.len(), SystemTerminal::is_interactive(), first_run)
        .then(|| greet(out, err))
}

fn should_greet(argument_count: usize, interactive: bool, first_run: bool) -> bool {
    argument_count == 1 && interactive && first_run
}

fn greet(out: &mut dyn Write, err: &mut dyn Write) -> Result<Outcome, CliError> {
    let session = Session::for_process(&InitArgs::default(), None);
    let next = {
        let (terminal, _interrupts) = open_terminal(true)?;
        let mut prompter = Prompter::new(terminal);
        talk(&mut prompter, &session)?
    };
    follow(next, out, err)
}

fn talk<T: Terminal>(prompter: &mut Prompter<T>, session: &Session) -> Result<Next, CliError> {
    let outcome = converse(prompter, session);
    settle(prompter, outcome, Next::Finished(Outcome::Interrupted))
}

fn converse<T: Terminal>(prompter: &mut Prompter<T>, session: &Session) -> Result<Next, CliError> {
    prompter.banner(TAGLINE)?;
    prompter.intro("Welcome to Sysora")?;
    let choices = [
        Choice::new("Set up Sysora").hint("answer a few questions and get a configuration file"),
        Choice::new("Check this host").hint("run sysora doctor"),
        Choice::new("Show the commands").hint("the same list as sysora --help"),
        Choice::new("Exit"),
    ];
    let picked = prompter.select(Select::new("What would you like to do?", &choices))?;
    match picked {
        SET_UP => configure(prompter, session).map(Next::Finished),
        CHECK => {
            prompter.outro("Checking this host")?;
            Ok(Next::Doctor)
        }
        COMMANDS => {
            prompter.outro("These are the commands")?;
            Ok(Next::Commands)
        }
        _ => {
            prompter.outro("Run sysora again whenever you want to set it up")?;
            Ok(Next::Finished(Outcome::Success))
        }
    }
}

fn follow(next: Next, out: &mut dyn Write, err: &mut dyn Write) -> Result<Outcome, CliError> {
    match next {
        Next::Finished(outcome) => Ok(outcome),
        Next::Doctor => commands::execute(
            Cli {
                config: None,
                #[cfg(feature = "intelligence")]
                providers: None,
                command: Command::Doctor,
            },
            out,
            err,
        ),
        Next::Commands => {
            out.write_all(Cli::command().render_help().to_string().as_bytes())?;
            Ok(Outcome::Success)
        }
    }
}

#[cfg(test)]
mod tests;
