use std::io::{self, Write};
use std::process::ExitCode;

use clap::Parser;
use sysora_cli::{Cli, execute, report};

fn main() -> ExitCode {
    let cli = Cli::parse();
    let mut out = io::stdout().lock();
    let mut err = io::stderr().lock();
    match execute(cli, &mut out, &mut err) {
        Ok(outcome) => outcome.exit_code(),
        Err(error) if error.is_broken_pipe() => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(err, "error: {}", report(&error));
            ExitCode::FAILURE
        }
    }
}
