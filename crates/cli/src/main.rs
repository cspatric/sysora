use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;

use clap::Parser;
use sysora_cli::{Cli, execute, report, welcome};

fn main() -> ExitCode {
    let arguments: Vec<OsString> = std::env::args_os().collect();
    #[cfg(feature = "sandbox")]
    if let Some(code) = sysora_cli::helper_dispatch(&arguments) {
        return code;
    }
    let mut out = io::stdout().lock();
    let mut err = io::stderr().lock();
    let result = welcome(&arguments, &mut out, &mut err)
        .unwrap_or_else(|| execute(Cli::parse_from(&arguments), &mut out, &mut err));
    match result {
        Ok(outcome) => outcome.exit_code(),
        Err(error) if error.is_broken_pipe() => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(err, "error: {}", report(&error));
            ExitCode::FAILURE
        }
    }
}
