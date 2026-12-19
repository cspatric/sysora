use std::io::{self, Write};
use std::process::ExitCode;

use clap::Parser;
use sysora_lab::cli::{Arguments, execute};

fn main() -> ExitCode {
    let arguments = Arguments::parse();
    let stdout = io::stdout();
    let mut out = stdout.lock();
    match execute(arguments, &mut out) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(io::stderr(), "sysora-lab: {error}");
            ExitCode::FAILURE
        }
    }
}
