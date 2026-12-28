use std::io::Write;

use sysora_telemetry::Timestamp;

use crate::{CliError, Locations, Outcome};

mod action;
pub(crate) mod args;
mod audit;
mod locations;
mod policy;
mod session;

use args::{ActionCommand, AuditCommand, PolicyCommand, SessionCommand};

pub fn audit(
    command: &AuditCommand,
    locations: &Locations,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    match command {
        AuditCommand::Init(args) => audit::init(args, locations, out),
        AuditCommand::Verify(args) => audit::verify(args, locations, out),
        AuditCommand::Show(args) => audit::show(args, locations, out),
    }
}

pub fn policy(
    command: &PolicyCommand,
    locations: &Locations,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    match command {
        PolicyCommand::Check(args) => policy::check(args, out),
        PolicyCommand::Simulate(args) => policy::simulate(args, locations, out),
        PolicyCommand::Show(args) => policy::show(args, locations, out),
    }
}

pub fn action(
    command: &ActionCommand,
    locations: &Locations,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    match command {
        ActionCommand::List => action::list(out),
        ActionCommand::DryRun(args) => action::run(args, None, true, locations, out),
        ActionCommand::Apply(args) => {
            action::run(&args.action, args.approve.as_deref(), false, locations, out)
        }
        ActionCommand::Rollback(args) => action::rollback(args, locations, out),
    }
}

pub fn session(
    command: &SessionCommand,
    locations: &Locations,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    match command {
        SessionCommand::List(args) => session::list(args, locations, out),
        SessionCommand::Show(args) => session::show(args, locations, out),
        SessionCommand::Resume(args) => session::resume(args, locations, out),
        SessionCommand::Cancel(args) => session::cancel(args, locations, out),
    }
}

pub(crate) fn fail(message: impl std::fmt::Display) -> CliError {
    CliError::Harness(message.to_string())
}

pub(crate) fn now() -> Timestamp {
    Timestamp::now()
}

pub(crate) fn operator_id() -> String {
    format!("uid-{}", rustix::process::geteuid().as_raw())
}

pub(crate) fn random_hex(bytes: usize) -> Result<String, CliError> {
    use std::io::Read;
    let mut buffer = vec![0_u8; bytes];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut buffer))
        .map_err(|error| fail(format!("cannot read random bytes: {}", error.kind())))?;
    let mut hex = String::with_capacity(bytes * 2);
    for byte in &buffer {
        hex.push(char::from_digit(u32::from(byte >> 4), 16).unwrap_or('0'));
        hex.push(char::from_digit(u32::from(byte & 15), 16).unwrap_or('0'));
    }
    Ok(hex)
}
