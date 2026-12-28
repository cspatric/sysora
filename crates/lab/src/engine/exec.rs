use std::env;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use crate::LabError;

pub fn which(program: &str) -> Option<PathBuf> {
    if program.contains('/') {
        return Some(PathBuf::from(program)).filter(|path| path.is_file());
    }
    env::split_paths(&env::var_os("PATH")?)
        .map(|directory| directory.join(program))
        .find(|candidate| candidate.is_file())
}

pub fn succeeds(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

pub fn output(program: &str, args: &[String]) -> Result<String, LabError> {
    let result =
        Command::new(program).args(args).stdin(Stdio::null()).output().map_err(|error| {
            LabError::Command { program: program.to_owned(), detail: error.to_string() }
        })?;
    if result.status.success() {
        Ok(String::from_utf8_lossy(&result.stdout).into_owned())
    } else {
        let detail = String::from_utf8_lossy(&result.stderr);
        Err(LabError::Command {
            program: program.to_owned(),
            detail: format!("{}: {}", result.status, detail.trim()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{output, succeeds, which};

    #[test]
    fn programs_are_looked_up_in_the_path() {
        assert!(which("true").is_some());
        assert!(which("no-such-program-for-the-lab").is_none());
        assert!(which("/no/such/file").is_none());
    }

    #[test]
    fn exit_status_and_output_are_reported() {
        assert!(succeeds("true", &[]));
        assert!(!succeeds("false", &[]));
        assert!(!succeeds("no-such-program-for-the-lab", &[]));
        assert_eq!(output("echo", &["hello".to_owned()]).unwrap().trim(), "hello");
        let error = output("false", &[]).unwrap_err().to_string();
        assert!(error.contains("false failed"));
    }
}
