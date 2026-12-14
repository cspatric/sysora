use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use clap::CommandFactory;
use sysora_agent::{Config, LogFormat, SinkConfig};
use sysora_collectors::{CgroupSettings, CollectorKind};
use sysora_prompt::testing::{ScriptedTerminal, typed};
use sysora_prompt::{Key, PromptError, Prompter};

use super::{NEXT_STEPS, TAGLINE, run};
use crate::args::Cli;
use crate::backup::backup_path;
use crate::init::Session;
use crate::init::scan::{Readiness, Scan};
use crate::locations::Locations;
use crate::testing::{Host, seen, shown};
use crate::{CliError, Outcome};

const DEFAULT_ANSWERS: usize = 7;

fn drive(session: &Session, keys: Vec<Key>) -> (Result<Outcome, CliError>, ScriptedTerminal) {
    let mut prompter = Prompter::new(ScriptedTerminal::new(keys));
    let outcome = run(&mut prompter, session);
    (outcome, prompter.into_terminal())
}

fn script(parts: &[&[Key]]) -> Vec<Key> {
    parts.concat()
}

fn enter(count: usize) -> Vec<Key> {
    vec![Key::Enter; count]
}

fn pick(digit: char) -> Vec<Key> {
    vec![Key::Char(digit), Key::Enter]
}

fn replace_with(text: &str) -> Vec<Key> {
    let mut keys = vec![Key::Ctrl('u')];
    keys.extend(typed(text));
    keys.push(Key::Enter);
    keys
}

fn loaded(path: &Path) -> Config {
    Config::load(path).unwrap()
}

fn written(session: &Session) -> Config {
    loaded(session.output.as_deref().unwrap())
}

fn host_with_containers(count: usize) -> Host {
    let host = Host::new();
    for index in 0..count {
        let name = format!("sys/fs/cgroup/system.slice/docker-{index:03}.scope");
        fs::create_dir_all(host.path().join(name)).unwrap();
    }
    fs::write(host.path().join("docker.sock"), "").unwrap();
    host
}

fn follow_containers(session: &Session) -> Vec<Key> {
    let scan = Scan::run(&session.paths, &session.models, &session.socket, session.now);
    let index =
        scan.collectors.iter().position(|report| report.kind == CollectorKind::Cgroup).unwrap();
    let preselected = !matches!(scan.collectors[index].readiness, Readiness::Unavailable(_));
    let mut keys = vec![Key::Down; index];
    if !preselected {
        keys.push(Key::Char(' '));
    }
    keys.push(Key::Enter);
    keys
}

#[test]
fn accepting_every_default_saves_a_file_that_loads_back() {
    let host = Host::new();
    let session = host.session();
    let (outcome, terminal) = drive(&session, enter(DEFAULT_ANSWERS));
    assert_eq!(outcome.unwrap(), Outcome::Success);
    assert_eq!(terminal.unread_keys(), 0);
    let config = written(&session);
    assert_eq!(config.agent.interval, Duration::from_secs(10));
    assert!(config.collectors.enabled.contains(&CollectorKind::Memory));
    assert!(!config.collectors.enabled.contains(&CollectorKind::Pressure));
    assert!(matches!(config.sinks.as_slice(), [SinkConfig::Stdout {}]));
    assert_eq!(config.status.path, host.home().join(".local/state/sysora/status.json"));
    assert!(!config.recorder.enabled);
    assert!(shown(&terminal, TAGLINE));
    assert!(shown(&terminal, "Sysora setup"));
    assert!(shown(&terminal, "Saved "));
    assert!(shown(&terminal, "Next steps"));
    assert!(shown(&terminal, "Sysora is ready"));
}

#[test]
fn the_host_is_described_before_the_first_question() {
    let host = Host::new();
    let session = host.session();
    let (_, terminal) = drive(&session, enter(DEFAULT_ANSWERS));
    assert!(shown(&terminal, "This host"));
    assert!(shown(&terminal, "can run here"));
    assert!(shown(&terminal, "unavailable"));
    assert!(shown(&terminal, "pressure"));
    assert!(shown(&terminal, "none installed yet"));
    assert!(shown(&terminal, "a regular user, so the setup is for your user"));
}

#[test]
fn what_the_host_lacks_is_offered_unchecked_with_its_reason() {
    let host = Host::new();
    let session = host.session();
    let (_, terminal) = drive(&session, enter(DEFAULT_ANSWERS));
    assert!(seen(&terminal, "memory and swap use"));
    assert!(seen(&terminal, "not available here"));
}

#[test]
fn another_interval_is_checked_before_it_is_accepted() {
    let host = Host::new();
    let session = host.session();
    let keys = script(&[
        &pick('5'),
        &replace_with("0s"),
        &replace_with("soon"),
        &replace_with("2m"),
        &enter(DEFAULT_ANSWERS - 1),
    ]);
    let (outcome, terminal) = drive(&session, keys);
    assert_eq!(outcome.unwrap(), Outcome::Success);
    assert_eq!(terminal.unread_keys(), 0);
    let config = written(&session);
    assert_eq!(config.agent.interval, Duration::from_secs(120));
    assert_eq!(config.store.stale_after, Duration::from_secs(720));
    assert!(seen(&terminal, "The interval must be at least 1 second"));
    assert!(seen(&terminal, "Use a number and a unit"));
}

#[test]
fn a_listed_interval_is_taken_as_it_is() {
    let host = Host::new();
    let session = host.session();
    let keys = script(&[&pick('1'), &enter(DEFAULT_ANSWERS - 1)]);
    let (outcome, _) = drive(&session, keys);
    assert_eq!(outcome.unwrap(), Outcome::Success);
    assert_eq!(written(&session).agent.interval, Duration::from_secs(2));
}

#[test]
fn at_least_one_collector_has_to_stay_selected() {
    let host = Host::new();
    let session = host.session();
    let keys = script(&[
        &enter(1),
        &[Key::Char(' '), Key::Enter],
        &[Key::Char(' '), Key::Enter],
        &enter(DEFAULT_ANSWERS - 2),
    ]);
    let (outcome, terminal) = drive(&session, keys);
    assert_eq!(outcome.unwrap(), Outcome::Success);
    assert_eq!(terminal.unread_keys(), 0);
    assert!(seen(&terminal, "Select at least one option"));
    assert!(written(&session).collectors.enabled.contains(&CollectorKind::Memory));
}

#[test]
fn escape_and_control_c_cancel_and_nothing_is_written() {
    for key in [Key::Escape, Key::Ctrl('c')] {
        let host = Host::new();
        let session = host.session();
        let (outcome, terminal) = drive(&session, vec![Key::Enter, key]);
        assert_eq!(outcome.unwrap(), Outcome::Interrupted);
        assert!(!session.output.as_ref().unwrap().exists());
        assert!(shown(&terminal, "Cancelled. Nothing was written."));
    }
}

#[test]
fn running_out_of_input_is_an_error_and_not_a_cancellation() {
    let host = Host::new();
    let session = host.session();
    let (outcome, _) = drive(&session, enter(2));
    assert!(matches!(outcome, Err(CliError::Prompt(PromptError::EndOfInput))), "{outcome:?}");
    assert!(!session.output.as_ref().unwrap().exists());
}

#[test]
fn the_review_shows_what_will_be_written() {
    let host = Host::new();
    let session = host.session();
    let keys = script(&[&pick('3'), &enter(DEFAULT_ANSWERS - 1)]);
    let (_, terminal) = drive(&session, keys);
    assert!(shown(&terminal, "Your configuration"));
    assert!(shown(&terminal, "[agent]"));
    assert!(shown(&terminal, "interval = \"30s\""));
    assert!(seen(&terminal, "Save to "));
}

#[test]
fn cancelling_at_the_review_writes_nothing() {
    let host = Host::new();
    let session = host.session();
    let keys = script(&[&enter(DEFAULT_ANSWERS - 1), &pick('3')]);
    let (outcome, terminal) = drive(&session, keys);
    assert_eq!(outcome.unwrap(), Outcome::Interrupted);
    assert!(!session.output.as_ref().unwrap().exists());
    assert!(shown(&terminal, "Nothing was written"));
}

#[test]
fn starting_over_asks_everything_again_and_the_last_answers_win() {
    let host = Host::new();
    let session = host.session();
    let keys =
        script(&[&enter(DEFAULT_ANSWERS - 1), &pick('2'), &pick('1'), &enter(DEFAULT_ANSWERS - 1)]);
    let (outcome, terminal) = drive(&session, keys);
    assert_eq!(outcome.unwrap(), Outcome::Success);
    assert_eq!(terminal.unread_keys(), 0);
    assert_eq!(written(&session).agent.interval, Duration::from_secs(2));
}

#[test]
fn a_dry_run_shows_the_file_and_finishes_without_saving() {
    let host = Host::new();
    let mut session = host.session();
    session.dry_run = true;
    let (outcome, terminal) = drive(&session, enter(DEFAULT_ANSWERS));
    assert_eq!(outcome.unwrap(), Outcome::Success);
    assert_eq!(terminal.unread_keys(), 0);
    assert!(!session.output.as_ref().unwrap().exists());
    assert!(seen(&terminal, "Finish without saving"));
    assert!(shown(&terminal, "Dry run: nothing was written"));
}

#[test]
fn an_existing_file_is_replaced_only_after_a_yes_and_leaves_a_backup() {
    let host = Host::new();
    let session = host.session();
    let path = session.output.clone().unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "[agent]\ninterval = \"45s\"\n").unwrap();
    let keys = script(&[&enter(DEFAULT_ANSWERS - 1), &[Key::Char('y')], &enter(1)]);
    let (outcome, terminal) = drive(&session, keys);
    assert_eq!(outcome.unwrap(), Outcome::Success);
    assert_eq!(terminal.unread_keys(), 0);
    assert!(seen(&terminal, "already exists."));
    let backup = backup_path(&path, session.now);
    assert_eq!(fs::read_to_string(&backup).unwrap(), "[agent]\ninterval = \"45s\"\n");
    assert_eq!(written(&session).agent.interval, Duration::from_secs(10));
    assert!(shown(&terminal, "The previous file is kept as"));
}

#[test]
fn declining_the_replacement_asks_for_another_place() {
    let host = Host::new();
    let session = host.session();
    let path = session.output.clone().unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "[agent]\ninterval = \"45s\"\n").unwrap();
    let other = host.path().join("elsewhere/sysora.toml");
    let keys = script(&[
        &enter(DEFAULT_ANSWERS - 1),
        &[Key::Char('n')],
        &replace_with(&other.display().to_string()),
        &enter(1),
    ]);
    let (outcome, terminal) = drive(&session, keys);
    assert_eq!(outcome.unwrap(), Outcome::Success);
    assert_eq!(terminal.unread_keys(), 0);
    assert_eq!(fs::read_to_string(&path).unwrap(), "[agent]\ninterval = \"45s\"\n");
    assert_eq!(loaded(&other).agent.interval, Duration::from_secs(10));
}

#[test]
fn force_skips_the_question_and_still_keeps_a_backup() {
    let host = Host::new();
    let mut session = host.session();
    session.force = true;
    let path = session.output.clone().unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "[agent]\ninterval = \"45s\"\n").unwrap();
    let (outcome, terminal) = drive(&session, enter(DEFAULT_ANSWERS));
    assert_eq!(outcome.unwrap(), Outcome::Success);
    assert_eq!(terminal.unread_keys(), 0);
    assert!(backup_path(&path, session.now).is_file());
}

#[test]
fn findings_can_go_to_a_file_or_to_both() {
    for (digit, sinks) in [('2', 1), ('3', 2)] {
        let host = Host::new();
        let session = host.session();
        let keys = script(&[&enter(2), &pick(digit), &enter(1), &enter(DEFAULT_ANSWERS - 3)]);
        let (outcome, terminal) = drive(&session, keys);
        assert_eq!(outcome.unwrap(), Outcome::Success);
        assert_eq!(terminal.unread_keys(), 0);
        let config = written(&session);
        assert_eq!(config.sinks.len(), sinks);
        let expected = host.home().join(".local/state/sysora/records.jsonl");
        assert!(
            matches!(config.sinks.last(), Some(SinkConfig::File { path, .. }) if path == &expected)
        );
    }
}

#[test]
fn the_status_file_can_be_left_out_and_the_cost_is_said() {
    let host = Host::new();
    let session = host.session();
    let keys = script(&[&enter(3), &pick('3'), &enter(DEFAULT_ANSWERS - 4)]);
    let (outcome, terminal) = drive(&session, keys);
    assert_eq!(outcome.unwrap(), Outcome::Success);
    assert!(!written(&session).status.enabled);
    assert!(seen(&terminal, "status, health, agent start and stop no longer work"));
}

#[test]
fn the_trace_recorder_says_what_it_costs_and_asks_where_to_write() {
    let host = Host::new();
    let session = host.session();
    let keys = script(&[&enter(4), &[Key::Char('y')], &enter(1), &enter(DEFAULT_ANSWERS - 5)]);
    let (outcome, terminal) = drive(&session, keys);
    assert_eq!(outcome.unwrap(), Outcome::Success);
    assert_eq!(terminal.unread_keys(), 0);
    let config = written(&session);
    assert!(config.recorder.enabled);
    assert_eq!(config.recorder.path, host.home().join(".local/state/sysora/trace.jsonl"));
    assert!(shown(&terminal, "a day at this interval"));
}

#[test]
fn advanced_settings_change_the_log_and_the_model_memory() {
    let host = Host::new();
    let session = host.session();
    let keys = script(&[
        &enter(5),
        &[Key::Char('y')],
        &pick('4'),
        &pick('2'),
        &replace_with("0"),
        &replace_with("64"),
        &enter(1),
    ]);
    let (outcome, terminal) = drive(&session, keys);
    assert_eq!(outcome.unwrap(), Outcome::Success);
    assert_eq!(terminal.unread_keys(), 0);
    let config = written(&session);
    assert_eq!(config.logging.level, "debug");
    assert_eq!(config.logging.format, LogFormat::Json);
    assert_eq!(config.models.memory_budget_mb, 64);
    assert!(seen(&terminal, "Give a whole number of megabytes"));
}

#[test]
fn containers_are_offered_when_the_cgroup_collector_runs_and_layouts_exist() {
    let host = host_with_containers(2);
    let session = host.session();
    let keys = script(&[
        &enter(1),
        &follow_containers(&session),
        &enter(1),
        &[Key::Char('n')],
        &enter(DEFAULT_ANSWERS - 2),
    ]);
    let (outcome, terminal) = drive(&session, keys);
    assert_eq!(outcome.unwrap(), Outcome::Success);
    assert_eq!(terminal.unread_keys(), 0);
    let config = written(&session);
    assert!(config.collectors.enabled.contains(&CollectorKind::Cgroup));
    assert_eq!(config.collectors.cgroup.paths, ["system.slice/docker-*.scope"]);
    assert!(!config.collectors.cgroup.names.enabled);
    assert!(seen(&terminal, "2 found, system.slice/docker-*.scope"));
}

#[test]
fn container_names_are_only_enabled_after_a_warning_and_a_yes() {
    let host = host_with_containers(2);
    let session = host.session();
    let keys = script(&[
        &enter(1),
        &follow_containers(&session),
        &enter(1),
        &[Key::Char('y')],
        &enter(DEFAULT_ANSWERS - 2),
    ]);
    let (outcome, terminal) = drive(&session, keys);
    assert_eq!(outcome.unwrap(), Outcome::Success);
    assert!(shown(&terminal, "root-equivalent"));
    assert!(written(&session).collectors.cgroup.names.enabled);
}

#[test]
fn no_name_question_is_asked_without_a_docker_socket() {
    let host = host_with_containers(2);
    fs::remove_file(host.path().join("docker.sock")).unwrap();
    let session = host.session();
    let keys =
        script(&[&enter(1), &follow_containers(&session), &enter(1), &enter(DEFAULT_ANSWERS - 2)]);
    let (outcome, terminal) = drive(&session, keys);
    assert_eq!(outcome.unwrap(), Outcome::Success);
    assert_eq!(terminal.unread_keys(), 0);
    assert!(!shown(&terminal, "root-equivalent"));
    assert!(!written(&session).collectors.cgroup.names.enabled);
}

#[test]
fn more_containers_than_the_agent_follows_are_pointed_out() {
    let limit = CgroupSettings::default().max_cgroups;
    let host = host_with_containers(limit + 1);
    let session = host.session();
    let keys = script(&[
        &enter(1),
        &follow_containers(&session),
        &enter(1),
        &[Key::Char('n')],
        &enter(DEFAULT_ANSWERS - 2),
    ]);
    let (outcome, terminal) = drive(&session, keys);
    assert_eq!(outcome.unwrap(), Outcome::Success);
    assert!(shown(&terminal, &format!("{} containers match", limit + 1)));
    assert!(shown(&terminal, &format!("follows up to {limit} at a time")));
}

#[test]
fn containers_are_not_asked_about_when_the_cgroup_collector_is_off() {
    let host = host_with_containers(2);
    let session = host.session();
    let (outcome, terminal) = drive(&session, enter(DEFAULT_ANSWERS));
    assert_eq!(outcome.unwrap(), Outcome::Success);
    assert_eq!(terminal.unread_keys(), 0);
    assert_eq!(written(&session).collectors.cgroup.paths, Vec::<String>::new());
    assert!(!seen(&terminal, "Which containers should be followed"));
}

#[test]
fn without_an_output_the_user_picks_where_the_file_goes() {
    let host = Host::new();
    let mut session = host.session();
    session.output = None;
    let expected = host.home().join(".config/sysora/sysora.toml");
    let (outcome, terminal) = drive(&session, enter(DEFAULT_ANSWERS + 1));
    assert_eq!(outcome.unwrap(), Outcome::Success);
    assert_eq!(terminal.unread_keys(), 0);
    assert!(seen(&terminal, "For your user"));
    assert!(expected.is_file());
    assert!(!shown(&terminal, "does not look there by default"));
}

#[test]
fn the_system_file_is_offered_to_root_and_flagged_for_everyone_else() {
    let cases = [
        (Locations::from_lookup(|_| None, true), "System-wide"),
        (Locations::from_lookup(|_| None, false), "System-wide, needs root"),
    ];
    for (locations, scope) in cases {
        let host = Host::new();
        let mut session = host.session();
        session.locations = locations;
        session.output = None;
        let keys = script(&[&enter(DEFAULT_ANSWERS - 1), &[Key::Escape]]);
        let (outcome, terminal) = drive(&session, keys);
        assert_eq!(outcome.unwrap(), Outcome::Interrupted);
        assert!(seen(&terminal, scope), "{scope}");
        assert!(seen(&terminal, "/etc/sysora/sysora.toml"));
        assert!(!host.path().join("out").exists());
    }
}

#[test]
fn a_file_saved_somewhere_else_comes_with_the_way_to_use_it() {
    let host = Host::new();
    let mut session = host.session();
    session.output = None;
    let other = host.path().join("custom/sysora.toml");
    let keys = script(&[
        &enter(DEFAULT_ANSWERS - 1),
        &pick('2'),
        &replace_with(&other.display().to_string()),
        &enter(1),
    ]);
    let (outcome, terminal) = drive(&session, keys);
    assert_eq!(outcome.unwrap(), Outcome::Success);
    assert_eq!(terminal.unread_keys(), 0);
    assert!(other.is_file());
    assert!(shown(&terminal, "does not look there by default"));
    assert!(shown(&terminal, "SYSORA_CONFIG"));
}

#[test]
fn a_path_must_be_absolute_and_not_a_directory() {
    let host = Host::new();
    let mut session = host.session();
    session.output = None;
    let keys = script(&[
        &enter(DEFAULT_ANSWERS - 1),
        &pick('2'),
        &replace_with("relative/sysora.toml"),
        &replace_with(&host.path().display().to_string()),
        &replace_with(&host.path().join("fine.toml").display().to_string()),
        &enter(1),
    ]);
    let (outcome, terminal) = drive(&session, keys);
    assert_eq!(outcome.unwrap(), Outcome::Success);
    assert_eq!(terminal.unread_keys(), 0);
    assert!(seen(&terminal, "Use an absolute path"));
    assert!(seen(&terminal, "That is a directory"));
    assert!(host.path().join("fine.toml").is_file());
}

#[test]
fn a_tilde_in_a_path_means_the_home_directory() {
    let host = Host::new();
    let mut session = host.session();
    session.output = None;
    let keys = script(&[
        &enter(DEFAULT_ANSWERS - 1),
        &pick('2'),
        &replace_with("~/mine/sysora.toml"),
        &enter(1),
    ]);
    let (outcome, _) = drive(&session, keys);
    assert_eq!(outcome.unwrap(), Outcome::Success);
    assert!(host.home().join("mine/sysora.toml").is_file());
}

#[test]
fn a_location_that_cannot_be_written_explains_what_to_do() {
    let host = Host::new();
    let mut session = host.session();
    let locked = host.path().join("locked");
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
    session.output = Some(locked.join("sysora.toml"));
    let (outcome, terminal) = drive(&session, enter(DEFAULT_ANSWERS));
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    match outcome {
        Err(CliError::Write { path, .. }) => {
            assert_eq!(path, locked.join("sysora.toml"));
            assert!(shown(&terminal, "Permission denied"));
        }
        Ok(_) => assert!(rustix::process::geteuid().is_root(), "writing should have failed"),
        Err(other) => panic!("unexpected error {other}"),
    }
}

#[test]
fn every_command_in_the_next_steps_exists() {
    let root = Cli::command();
    let lines: Vec<&str> = NEXT_STEPS.lines().collect();
    assert_ne!(lines.len(), 0);
    for line in lines {
        let (invocation, description) = line.split_once("  ").unwrap();
        assert_ne!(description.trim(), "", "{line}");
        let mut words = invocation.split_whitespace();
        assert_eq!(words.next(), Some("sysora"), "{line}");
        let mut command = &root;
        let mut named = 0;
        for word in words {
            command = command
                .find_subcommand(word)
                .unwrap_or_else(|| panic!("`{line}` names a command that does not exist: {word}"));
            named += 1;
        }
        assert_ne!(named, 0, "{line}");
    }
}
