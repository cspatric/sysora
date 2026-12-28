mod document;
mod files;
mod flow;
mod scan;
mod session;
mod setup;

use std::io::Write;
use std::path::Path;

use sysora_prompt::{PromptError, Prompter};

use crate::args::InitArgs;
use crate::{CliError, Outcome};

#[cfg(feature = "intelligence")]
pub(crate) use files::write as write_atomically;
pub(crate) use flow::{TAGLINE, configure, settle};
pub(crate) use session::{Session, open_terminal};
pub use setup::SetupError;

pub(crate) fn execute(
    args: &InitArgs,
    config_flag: Option<&Path>,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let session = Session::for_process(args, config_flag);
    if args.non_interactive {
        return answer_from_options(args, &session, out);
    }
    let (terminal, _interrupts) =
        open_terminal(!args.no_animation).map_err(|error| match error {
            PromptError::NotInteractive => CliError::NeedsTerminal,
            other => CliError::from(other),
        })?;
    let mut prompter = Prompter::new(terminal);
    let outcome = flow::run(&mut prompter, &session)?;
    offer_providers(&mut prompter, &session, outcome, out)
}

#[cfg(feature = "intelligence")]
fn offer_providers(
    prompter: &mut Prompter<sysora_prompt::SystemTerminal>,
    session: &Session,
    outcome: Outcome,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    if outcome != Outcome::Success || session.dry_run {
        return Ok(outcome);
    }
    let env = crate::providers::env(None, session.now);
    let offered = crate::providers::offer(prompter, &env, out);
    settle(prompter, offered, ()).map(|()| outcome)
}

#[cfg(not(feature = "intelligence"))]
fn offer_providers(
    prompter: &mut Prompter<sysora_prompt::SystemTerminal>,
    _session: &Session,
    outcome: Outcome,
    _out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    if outcome == Outcome::Success {
        prompter.info(
            "This build has no model providers. Build with the intelligence feature to configure them.",
        )?;
    }
    Ok(outcome)
}

fn answer_from_options(
    args: &InitArgs,
    session: &Session,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let setup = setup::Setup::from_args(args, &session.locations)?;
    let config = setup.config();
    let text = document::render(&config)?;
    document::verify(&text, &config)?;
    if session.dry_run {
        out.write_all(text.as_bytes())?;
        return Ok(Outcome::Success);
    }
    let path = session.output.clone().unwrap_or_else(|| session.locations.config_target());
    if path.exists() && !session.force {
        return Err(CliError::Exists(path));
    }
    let written = files::write(&path, &text, session.now)?;
    writeln!(out, "Wrote {}", path.display())?;
    if let Some(backup) = written.backup {
        writeln!(out, "Kept the previous file as {}", backup.display())?;
    }
    Ok(Outcome::Success)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::time::Duration;

    use sysora_agent::Config;
    use sysora_telemetry::Timestamp;

    use super::answer_from_options;
    use crate::args::{InitArgs, SinkChoice};
    use crate::backup::backup_path;
    use crate::init::session::Session;
    use crate::locations::Locations;
    use crate::{CliError, Outcome};

    fn session(dir: &std::path::Path) -> Session {
        let defaults = Config::default();
        Session {
            locations: Locations::from_lookup(
                |name| (name == "HOME").then(|| dir.to_path_buf()),
                false,
            ),
            paths: defaults.paths,
            models: defaults.models,
            socket: dir.join("docker.sock"),
            output: Some(dir.join("out/sysora.toml")),
            force: false,
            dry_run: false,
            now: Timestamp::from_unix_millis(1_797_267_000_000),
        }
    }

    fn run(args: &InitArgs, session: &Session) -> Result<(Outcome, String), CliError> {
        let mut out = Vec::new();
        let outcome = answer_from_options(args, session, &mut out)?;
        Ok((outcome, String::from_utf8(out).unwrap()))
    }

    #[test]
    fn the_options_become_a_file_that_loads_back_as_asked() {
        let dir = tempfile::tempdir().unwrap();
        let session = session(dir.path());
        let args = InitArgs {
            interval: Some(Duration::from_secs(30)),
            sink: Some(SinkChoice::Both),
            sink_path: Some(dir.path().join("records.jsonl")),
            no_status: true,
            ..InitArgs::default()
        };
        let (outcome, printed) = run(&args, &session).unwrap();
        assert_eq!(outcome, Outcome::Success);
        let path = session.output.clone().unwrap();
        assert_eq!(printed, format!("Wrote {}\n", path.display()));
        let config = Config::load(&path).unwrap();
        assert_eq!(config.agent.interval, Duration::from_secs(30));
        assert_eq!(config.sinks.len(), 2);
        assert!(!config.status.enabled);
    }

    #[test]
    fn a_dry_run_prints_the_file_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = session(dir.path());
        session.dry_run = true;
        let args = InitArgs { interval: Some(Duration::from_secs(5)), ..InitArgs::default() };
        let (outcome, printed) = run(&args, &session).unwrap();
        assert_eq!(outcome, Outcome::Success);
        assert!(printed.contains("[agent]\ninterval = \"5s\""), "{printed}");
        assert!(!session.output.unwrap().exists());
    }

    #[test]
    fn an_existing_file_needs_force_and_leaves_a_backup() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = session(dir.path());
        let path = session.output.clone().unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "[agent]\ninterval = \"45s\"\n").unwrap();
        let args = InitArgs::default();
        let error = run(&args, &session).unwrap_err();
        assert!(matches!(&error, CliError::Exists(existing) if existing == &path), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "[agent]\ninterval = \"45s\"\n");

        session.force = true;
        let (_, printed) = run(&args, &session).unwrap();
        let backup = backup_path(&path, session.now);
        assert!(printed.contains(&format!("Kept the previous file as {}", backup.display())));
        assert_eq!(fs::read_to_string(backup).unwrap(), "[agent]\ninterval = \"45s\"\n");
        assert_eq!(Config::load(&path).unwrap().agent.interval, Duration::from_secs(10));
    }

    #[test]
    fn a_value_the_agent_would_refuse_is_refused_before_anything_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let session = session(dir.path());
        let args = InitArgs { interval: Some(Duration::ZERO), ..InitArgs::default() };
        let error = run(&args, &session).unwrap_err();
        assert!(matches!(error, CliError::Config(_)), "{error}");
        assert!(!session.output.unwrap().exists());
    }

    #[test]
    fn a_relative_path_is_refused_with_the_name_of_the_option() {
        let dir = tempfile::tempdir().unwrap();
        let session = session(dir.path());
        let args =
            InitArgs { status_path: Some(PathBuf::from("status.json")), ..InitArgs::default() };
        let error = run(&args, &session).unwrap_err();
        assert!(matches!(error, CliError::Setup(_)), "{error}");
    }

    #[test]
    fn without_an_output_the_file_goes_where_the_commands_will_look() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = session(dir.path());
        session.output = None;
        let (_, printed) = run(&InitArgs::default(), &session).unwrap();
        let expected = dir.path().join(".config/sysora/sysora.toml");
        assert_eq!(printed, format!("Wrote {}\n", expected.display()));
        assert!(expected.is_file());
    }
}
