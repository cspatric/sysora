use sysora_prompt::testing::ScriptedTerminal;
use sysora_prompt::{Key, Prompter};

use super::{Next, follow, should_greet, talk};
use crate::init::TAGLINE;
use crate::testing::{Host, seen, shown};
use crate::{CliError, Outcome};

fn talk_with(host: &Host, keys: Vec<Key>) -> (Result<Next, CliError>, ScriptedTerminal) {
    let session = host.session();
    let mut prompter = Prompter::new(ScriptedTerminal::new(keys));
    let next = talk(&mut prompter, &session);
    (next, prompter.into_terminal())
}

#[test]
fn only_a_bare_command_on_a_terminal_at_a_first_run_is_greeted() {
    assert!(should_greet(1, true, true));
    assert!(!should_greet(2, true, true));
    assert!(!should_greet(1, false, true));
    assert!(!should_greet(1, true, false));
}

#[test]
fn the_menu_names_what_can_be_done() {
    let host = Host::new();
    let (_, terminal) = talk_with(&host, vec![Key::Char('4'), Key::Enter]);
    for text in [
        TAGLINE,
        "Welcome to Sysora",
        "What would you like to do?",
        "Set up Sysora",
        "Check this host",
        "Show the commands",
        "Exit",
    ] {
        assert!(seen(&terminal, text), "{text}");
    }
}

#[test]
fn each_entry_of_the_menu_leads_to_its_step() {
    let choices =
        [('2', Next::Doctor), ('3', Next::Commands), ('4', Next::Finished(Outcome::Success))];
    for (digit, expected) in choices {
        let host = Host::new();
        let (next, terminal) = talk_with(&host, vec![Key::Char(digit), Key::Enter]);
        assert_eq!(next.unwrap(), expected);
        assert_eq!(terminal.unread_keys(), 0);
    }
}

#[test]
fn setting_up_from_the_menu_runs_the_same_interview() {
    let host = Host::new();
    let mut keys = vec![Key::Enter];
    keys.extend([Key::Enter; 7]);
    let (next, terminal) = talk_with(&host, keys);
    assert_eq!(next.unwrap(), Next::Finished(Outcome::Success));
    assert_eq!(terminal.unread_keys(), 0);
    assert!(host.path().join("out/sysora.toml").is_file());
    assert!(shown(&terminal, "Sysora is ready"));
}

#[test]
fn leaving_the_menu_or_the_setup_early_is_a_clean_interruption() {
    let host = Host::new();
    let (next, terminal) = talk_with(&host, vec![Key::Escape]);
    assert_eq!(next.unwrap(), Next::Finished(Outcome::Interrupted));
    assert!(shown(&terminal, "Cancelled."));
    let (next, terminal) = talk_with(&host, vec![Key::Enter, Key::Escape]);
    assert_eq!(next.unwrap(), Next::Finished(Outcome::Interrupted));
    assert!(shown(&terminal, "Nothing was written"));
    assert!(!host.path().join("out/sysora.toml").exists());
}

#[test]
fn showing_the_commands_prints_the_help_and_a_finished_outcome_is_passed_on() {
    let mut out = Vec::new();
    let mut err = Vec::new();
    assert_eq!(follow(Next::Commands, &mut out, &mut err).unwrap(), Outcome::Success);
    let help = String::from_utf8(out).unwrap();
    assert!(help.contains("Usage: sysora"), "{help}");
    for command in ["init", "run", "doctor", "snapshot"] {
        assert!(help.contains(command), "{help}");
    }
    assert_eq!(err, Vec::<u8>::new());

    let mut out = Vec::new();
    let outcome = follow(Next::Finished(Outcome::Failure), &mut out, &mut err).unwrap();
    assert_eq!(outcome, Outcome::Failure);
    assert_eq!(out, Vec::<u8>::new());
}
