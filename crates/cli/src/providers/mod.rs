pub(crate) mod args;
mod commands;
mod interview;
mod store;

use std::io::Write;
use std::path::Path;

use sysora_prompt::{Confirm, Prompter, Terminal};
use sysora_secret::SecretStore;
use sysora_telemetry::Timestamp;

pub use args::{AgentRoleCommand, ProviderCommand, TestCommand};
pub(crate) use commands::Env;

use crate::{CliError, Locations, Outcome};

pub(crate) fn env(flag: Option<&Path>, now: Timestamp) -> Env {
    Env { flag: flag.map(Path::to_path_buf), locations: Locations::from_process(), now }
}

fn credentials(env: &Env) -> Option<SecretStore> {
    let target = store::target(env.flag.as_deref(), &env.locations);
    target.parent().map(|directory| SecretStore::new(directory.join("credentials")))
}

pub(crate) fn config_provider(
    env: &Env,
    command: &ProviderCommand,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    match command {
        ProviderCommand::Add(args) => {
            if args.kind.is_none() && !args.non_interactive {
                return add_interactively(env, args, out);
            }
            commands::add(env, args, out)
        }
        ProviderCommand::List(args) => commands::list(env, args, out),
        ProviderCommand::Show(args) => commands::show(env, args, out),
        ProviderCommand::Remove(args) => commands::remove(env, args, out),
        ProviderCommand::Test(args) => commands::test(env, args, out),
    }
}

pub(crate) fn test(
    env: &Env,
    args: &args::ProviderTestArgs,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    commands::test(env, args, out)
}

pub(crate) fn config_agent(
    env: &Env,
    command: &AgentRoleCommand,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    match command {
        AgentRoleCommand::Set(args) => commands::agent_set(env, args, out),
        AgentRoleCommand::Show(args) => commands::agent_show(env, args, out),
    }
}

pub(crate) fn gateway(
    flag: Option<&Path>,
    role: &str,
    provider: Option<&str>,
) -> Result<sysora_provider::Gateway, CliError> {
    let locations = Locations::from_process();
    let mut file = store::load(store::find(flag, &locations).as_deref(), false)?;
    if let Some(name) = provider {
        let entry = sysora_intelligence::AgentEntry {
            provider: name.to_owned(),
            ..sysora_intelligence::AgentEntry::default()
        };
        file.agents.insert(role.to_owned(), entry);
    }
    if !file.agents.contains_key(role) {
        return Err(CliError::Providers(format!(
            "no provider is configured for the role `{role}`, nothing was sent: run `sysora config agent set {role} --provider NAME`"
        )));
    }
    file.build(&sysora_secret::Resolver::from_process(), None).map_err(store::failure)
}

pub(crate) fn check(env: &Env, out: &mut dyn Write) -> Result<(), CliError> {
    commands::check(env, out)
}

fn add_interactively(
    env: &Env,
    args: &args::ProviderAddArgs,
    out: &mut dyn Write,
) -> Result<Outcome, CliError> {
    let (terminal, _interrupts) =
        crate::init::open_terminal(true).map_err(|error| match error {
            sysora_prompt::PromptError::NotInteractive => CliError::Providers(
                "asking questions needs a terminal: pass --kind, --class and --model instead"
                    .to_owned(),
            ),
            other => CliError::from(other),
        })?;
    let mut prompter = Prompter::new(terminal);
    let store = credentials(env);
    let answer = interview::provider(
        &mut prompter,
        store.as_ref().filter(|_| !args.dry_run),
        Some(&args.name),
    )?;
    commands::add_entry(env, &answer.name, answer.entry, args.replace, args.dry_run, out)
}

pub(crate) fn offer<T: Terminal>(
    prompter: &mut Prompter<T>,
    env: &Env,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let wanted = prompter.confirm(
        Confirm::new("Set up a model provider now? (optional, the agent works without)")
            .initial(false),
    )?;
    if !wanted {
        return Ok(());
    }
    let store = credentials(env);
    let answer = interview::provider(prompter, store.as_ref(), None)?;
    let mut sink = Vec::new();
    commands::add_entry(env, &answer.name, answer.entry, false, false, &mut sink)?;
    out.write_all(&sink)?;
    prompter.success(String::from_utf8_lossy(&sink).trim())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use sysora_prompt::testing::{ScriptedTerminal, typed};
    use sysora_prompt::{Key, Prompter};
    use sysora_telemetry::Timestamp;

    use super::{Env, offer};
    use crate::Locations;

    const SECRET: &str = "sk-typed-in-the-wizard-5566778899";

    fn env(dir: &Path) -> Env {
        Env {
            flag: Some(dir.join("providers.toml")),
            locations: Locations::from_lookup(|_| None, false),
            now: Timestamp::from_unix_millis(1_797_267_000_000),
        }
    }

    fn keys(parts: &[Vec<Key>]) -> Vec<Key> {
        parts.iter().flatten().copied().collect()
    }

    fn enter() -> Vec<Key> {
        vec![Key::Enter]
    }

    fn line(text: &str) -> Vec<Key> {
        let mut keys = typed(text);
        keys.push(Key::Enter);
        keys
    }

    #[test]
    fn declining_the_offer_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut prompter = Prompter::new(ScriptedTerminal::new(enter()));
        let mut out = Vec::new();
        offer(&mut prompter, &env(dir.path()), &mut out).unwrap();
        assert!(!dir.path().join("providers.toml").exists());
        assert_eq!(prompter.terminal().unread_keys(), 0);
    }

    #[test]
    fn a_provider_with_a_reference_is_written_as_asked() {
        let dir = tempfile::tempdir().unwrap();
        let script = keys(&[
            vec![Key::Char('y')],
            vec![Key::Down, Key::Down, Key::Enter],
            enter(),
            vec![Key::Down, Key::Down, Key::Enter],
            line("claude-test"),
            enter(),
            line("WIZARD_KEY"),
            line("200000"),
        ]);
        let mut prompter = Prompter::new(ScriptedTerminal::new(script));
        let mut out = Vec::new();
        offer(&mut prompter, &env(dir.path()), &mut out).unwrap();
        let file = fs::read_to_string(dir.path().join("providers.toml")).unwrap();
        assert!(file.contains("kind = \"anthropic\""), "{file}");
        assert!(file.contains("class = \"external\""), "{file}");
        assert!(file.contains("api_key = \"env:WIZARD_KEY\""), "{file}");
        assert!(file.contains("context_window = 200000"), "{file}");
        assert_eq!(prompter.terminal().unread_keys(), 0);
    }

    #[test]
    fn a_typed_key_is_stored_in_a_private_file_and_never_shown() {
        let dir = tempfile::tempdir().unwrap();
        let script = keys(&[
            vec![Key::Char('y')],
            vec![Key::Down, Key::Down, Key::Enter],
            line("anthropic-main"),
            vec![Key::Down, Key::Down, Key::Enter],
            line("claude-test"),
            vec![Key::Down, Key::Down, Key::Enter],
            line(SECRET),
            line("200000"),
        ]);
        let mut prompter = Prompter::new(ScriptedTerminal::new(script));
        let mut out = Vec::new();
        offer(&mut prompter, &env(dir.path()), &mut out).unwrap();
        let file = fs::read_to_string(dir.path().join("providers.toml")).unwrap();
        assert!(!file.contains(SECRET));
        assert!(file.contains("api_key = \"file:"), "{file}");
        let stored = dir.path().join("credentials");
        let found = fs::read_dir(&stored)
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| fs::read_to_string(entry.path()).is_ok_and(|text| text.contains(SECRET)));
        assert!(found, "the key must be in the credentials directory");
        let screen = prompter.terminal().transcript();
        assert!(!screen.contains(SECRET));
        assert!(!String::from_utf8_lossy(&out).contains(SECRET));
    }
}
