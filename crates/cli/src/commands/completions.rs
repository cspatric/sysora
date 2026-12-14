use std::io::Write;

use clap::CommandFactory;
use clap_complete::generate;

use crate::args::{Cli, CompletionsArgs};
use crate::{CliError, Outcome};

pub(crate) fn execute(args: &CompletionsArgs, out: &mut dyn Write) -> Result<Outcome, CliError> {
    let mut command = Cli::command();
    let name = command.get_name().to_owned();
    let mut script = Vec::new();
    generate(args.shell, &mut command, name, &mut script);
    out.write_all(&script)?;
    Ok(Outcome::Success)
}

#[cfg(test)]
mod tests {
    use clap::{CommandFactory, ValueEnum};
    use clap_complete::Shell;

    use super::execute;
    use crate::args::{Cli, CompletionsArgs};

    fn script(shell: Shell) -> String {
        let mut out = Vec::new();
        execute(&CompletionsArgs { shell }, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn every_shell_gets_a_script_for_the_sysora_binary() {
        for shell in Shell::value_variants() {
            let text = script(*shell);
            assert!(!text.trim().is_empty(), "{shell} printed nothing");
            assert!(text.contains("sysora"), "{shell} never names the binary");
        }
    }

    #[test]
    fn the_scripts_offer_every_command_of_the_real_command_tree() {
        let command = Cli::command();
        let names: Vec<&str> = command
            .get_subcommands()
            .filter(|subcommand| !subcommand.is_hide_set())
            .map(clap::Command::get_name)
            .collect();
        assert!(names.contains(&"agent") && names.contains(&"completions"), "{names:?}");
        for shell in [Shell::Bash, Shell::Zsh, Shell::Fish] {
            let text = script(shell);
            for name in &names {
                assert!(text.contains(name), "{shell} does not offer `{name}`");
            }
        }
    }

    #[test]
    fn the_script_follows_the_command_tree_down_to_the_subcommands() {
        let text = script(Shell::Bash);
        for name in ["start", "stop", "install", "verify", "check", "show"] {
            assert!(text.contains(name), "bash does not offer `{name}`");
        }
    }

    #[test]
    fn two_runs_print_the_same_script() {
        for shell in Shell::value_variants() {
            assert_eq!(script(*shell), script(*shell), "{shell}");
        }
    }

    #[test]
    fn a_failing_writer_is_an_error_and_not_a_panic() {
        struct Closed;
        impl std::io::Write for Closed {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let error = execute(&CompletionsArgs { shell: Shell::Bash }, &mut Closed).unwrap_err();
        assert!(error.is_broken_pipe(), "{error}");
    }
}
