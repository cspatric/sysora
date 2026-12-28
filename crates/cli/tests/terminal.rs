#![allow(clippy::unwrap_used)]

use std::collections::HashSet;
use std::fs;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::str;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{Mode, OFlags, open};
use rustix::io::{read, write};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{LocalModes, Winsize, tcgetattr, tcsetwinsize};
use sysora_prompt::testing::Screen;

const PATIENCE: Duration = Duration::from_secs(30);
const COLUMNS: u16 = 100;
const ROWS: u16 = 40;
const SYSTEM_CONFIG: &str = "/etc/sysora/sysora.toml";
const RESTORED_CURSOR: &str = "\u{1b}[0m\u{1b}[?25h";
const ENTER: &str = "\r";
const ESCAPE: &str = "\u{1b}";
const CONTROL_C: &str = "\u{3}";

const QUESTIONS: [&str; 9] = [
    "How often should the agent look at this host?",
    "Which collectors should run?",
    "Which containers should be followed one by one?",
    "Show container names instead of ids?",
    "Where should the agent send its findings and incidents?",
    "Where should the agent keep its status file?",
    "Record every round to a trace?",
    "Change advanced settings?",
    "Is this right?",
];

#[derive(Clone, Copy)]
enum Look {
    Plain,
    Rich,
}

struct Pty {
    master: OwnedFd,
    slave: OwnedFd,
    child: Child,
    screen: Screen,
    raw: String,
    pending: Vec<u8>,
}

impl Pty {
    fn start(display: Look, home: &Path, arguments: &[&str]) -> Self {
        Self::start_with(display, home, arguments, &[])
    }

    fn start_with(
        display: Look,
        home: &Path,
        arguments: &[&str],
        environment: &[(&str, &str)],
    ) -> Self {
        let master =
            openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC).unwrap();
        grantpt(&master).unwrap();
        unlockpt(&master).unwrap();
        let name = ptsname(&master, Vec::new()).unwrap();
        let slave =
            open(name.as_c_str(), OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC, Mode::empty())
                .unwrap();
        let window = Winsize { ws_row: ROWS, ws_col: COLUMNS, ws_xpixel: 0, ws_ypixel: 0 };
        tcsetwinsize(&master, window).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_sysora"));
        command.args(arguments).env_clear().env("HOME", home);
        match display {
            Look::Plain => command.env("TERM", "dumb").env("LANG", "C"),
            Look::Rich => command
                .env("TERM", "xterm-256color")
                .env("COLORTERM", "truecolor")
                .env("LANG", "en_US.UTF-8"),
        };
        command.envs(environment.iter().copied());
        let child = command
            .stdin(Stdio::from(slave.try_clone().unwrap()))
            .stdout(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::from(slave.try_clone().unwrap()))
            .spawn()
            .unwrap();
        Self {
            master,
            slave,
            child,
            screen: Screen::new(usize::from(COLUMNS)),
            raw: String::new(),
            pending: Vec::new(),
        }
    }

    fn absorb(&mut self, bytes: &[u8]) {
        self.pending.extend_from_slice(bytes);
        let valid = match str::from_utf8(&self.pending) {
            Ok(text) => text.len(),
            Err(error) => error.valid_up_to(),
        };
        let complete = str::from_utf8(&self.pending[..valid]).unwrap();
        let cut = incomplete_escape(complete);
        let chunk: Vec<u8> = self.pending.drain(..cut).collect();
        let text = String::from_utf8(chunk).unwrap();
        self.raw.push_str(&text);
        self.screen.write(&text);
    }

    fn pump(&mut self, wait: Duration) {
        let deadline = Instant::now() + wait;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let timeout = Timespec {
                tv_sec: remaining.as_secs().try_into().unwrap(),
                tv_nsec: remaining.subsec_nanos().into(),
            };
            let mut watched = [PollFd::new(&self.master, PollFlags::IN)];
            if poll(&mut watched, Some(&timeout)).unwrap() == 0 {
                return;
            }
            let mut buffer = [0_u8; 4096];
            match read(&self.master, &mut buffer[..]) {
                Ok(0) | Err(_) => return,
                Ok(count) => self.absorb(&buffer[..count]),
            }
        }
    }

    fn text(&self) -> String {
        self.screen.text()
    }

    fn shows(&self, needle: &str) -> bool {
        self.text().contains(needle)
    }

    fn expect(&mut self, needle: &str) {
        let deadline = Instant::now() + PATIENCE;
        while !self.shows(needle) {
            assert!(Instant::now() < deadline, "waited for {needle:?} and saw:\n{}", self.text());
            self.pump(Duration::from_millis(50));
        }
    }

    fn send(&self, keys: &str) {
        let bytes = keys.as_bytes();
        let mut sent = 0;
        while sent < bytes.len() {
            sent += write(&self.master, &bytes[sent..]).unwrap();
        }
    }

    fn answer_every_question_with_its_default(&mut self) {
        let mut answered = HashSet::new();
        let deadline = Instant::now() + PATIENCE;
        while !answered.contains(QUESTIONS[QUESTIONS.len() - 1]) {
            assert!(
                Instant::now() < deadline,
                "stuck after {} answers, the screen shows:\n{}",
                answered.len(),
                self.text()
            );
            self.pump(Duration::from_millis(50));
            for question in QUESTIONS {
                if !answered.contains(question) && self.shows(question) {
                    self.send(ENTER);
                    answered.insert(question);
                }
            }
        }
        #[cfg(feature = "intelligence")]
        {
            self.expect("Set up a model provider now?");
            self.send(ENTER);
        }
    }

    fn finish(&mut self) -> ExitStatus {
        let deadline = Instant::now() + PATIENCE;
        loop {
            self.pump(Duration::from_millis(50));
            if let Some(status) = self.child.try_wait().unwrap() {
                self.pump(Duration::from_millis(300));
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "the command did not end, the screen shows:\n{}",
                self.text()
            );
        }
    }

    fn signal(&self, name: &str) {
        let status = Command::new("kill")
            .arg(format!("-{name}"))
            .arg(self.child.id().to_string())
            .status()
            .unwrap();
        assert!(status.success());
    }

    fn terminal_is_cooked_again(&self) -> bool {
        let cooked = LocalModes::ICANON | LocalModes::ECHO | LocalModes::ISIG;
        tcgetattr(&self.slave).unwrap().local_modes.contains(cooked)
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        if self.child.try_wait().unwrap().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn incomplete_escape(text: &str) -> usize {
    let Some(start) = text.rfind('\u{1b}') else {
        return text.len();
    };
    let finished = text[start + 1..]
        .strip_prefix('[')
        .is_some_and(|rest| rest.chars().any(|character| ('@'..='~').contains(&character)));
    if finished { text.len() } else { start }
}

fn target(home: &Path) -> PathBuf {
    home.join("chosen/sysora.toml")
}

fn command_output(home: &Path, arguments: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_sysora"))
        .args(arguments)
        .env_clear()
        .env("HOME", home)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn system_configuration_exists() -> bool {
    Path::new(SYSTEM_CONFIG).is_file()
}

#[test]
fn the_setup_asks_its_questions_and_writes_a_file_the_agent_accepts() {
    let home = tempfile::tempdir().unwrap();
    let file = target(home.path());
    let arguments = ["init", "--output", file.to_str().unwrap(), "--no-animation"];
    let mut terminal = Pty::start(Look::Plain, home.path(), &arguments);
    terminal.answer_every_question_with_its_default();
    let status = terminal.finish();
    assert_eq!(status.code(), Some(0), "{}", terminal.text());
    assert!(terminal.shows("Saved "), "{}", terminal.text());
    assert!(terminal.shows("Sysora is ready"), "{}", terminal.text());
    assert!(file.is_file());
    assert!(terminal.terminal_is_cooked_again());
    assert!(terminal.raw.contains(RESTORED_CURSOR));

    let checked =
        command_output(home.path(), &["--config", file.to_str().unwrap(), "config", "check"]);
    assert_eq!(checked.status.code(), Some(0), "{}", String::from_utf8_lossy(&checked.stderr));
}

#[test]
fn escape_cancels_the_setup_and_nothing_is_written() {
    let home = tempfile::tempdir().unwrap();
    let file = target(home.path());
    let arguments = ["init", "--output", file.to_str().unwrap(), "--no-animation"];
    let mut terminal = Pty::start(Look::Plain, home.path(), &arguments);
    terminal.expect(QUESTIONS[0]);
    terminal.send(ESCAPE);
    let status = terminal.finish();
    assert_eq!(status.code(), Some(130), "{}", terminal.text());
    assert!(terminal.shows("Nothing was written"), "{}", terminal.text());
    assert!(!file.exists());
    assert!(terminal.terminal_is_cooked_again());
}

#[test]
fn control_c_cancels_the_setup_too() {
    let home = tempfile::tempdir().unwrap();
    let file = target(home.path());
    let arguments = ["init", "--output", file.to_str().unwrap(), "--no-animation"];
    let mut terminal = Pty::start(Look::Plain, home.path(), &arguments);
    terminal.expect(QUESTIONS[0]);
    terminal.send(CONTROL_C);
    let status = terminal.finish();
    assert_eq!(status.code(), Some(130), "{}", terminal.text());
    assert!(!file.exists());
}

fn a_signal_ends_the_setup_cleanly_and_gives_the_terminal_back(name: &str) {
    let home = tempfile::tempdir().unwrap();
    let file = target(home.path());
    let arguments = ["init", "--output", file.to_str().unwrap(), "--no-animation"];
    let mut terminal = Pty::start(Look::Plain, home.path(), &arguments);
    terminal.expect(QUESTIONS[0]);
    terminal.signal(name);
    let status = terminal.finish();
    assert_eq!(status.code(), Some(130), "{name}: {}", terminal.text());
    assert!(!file.exists());
    assert!(terminal.raw.contains(RESTORED_CURSOR));
    assert!(terminal.terminal_is_cooked_again());
}

#[test]
fn a_termination_signal_ends_the_setup_cleanly_and_gives_the_terminal_back() {
    a_signal_ends_the_setup_cleanly_and_gives_the_terminal_back("TERM");
}

#[test]
fn an_interrupt_signal_ends_the_setup_cleanly_and_gives_the_terminal_back() {
    a_signal_ends_the_setup_cleanly_and_gives_the_terminal_back("INT");
}

#[test]
fn a_hangup_signal_ends_the_setup_cleanly_and_gives_the_terminal_back() {
    a_signal_ends_the_setup_cleanly_and_gives_the_terminal_back("HUP");
}

#[test]
fn a_colourful_terminal_gets_the_banner_the_spinner_and_a_clean_exit() {
    let home = tempfile::tempdir().unwrap();
    let file = target(home.path());
    let arguments = ["init", "--output", file.to_str().unwrap()];
    let mut terminal = Pty::start(Look::Rich, home.path(), &arguments);
    terminal.expect(QUESTIONS[0]);
    assert!(terminal.raw.contains("\u{1b}[38;2;"), "no truecolor in the output");
    assert!(terminal.shows("Observe Linux hosts with small local models"), "{}", terminal.text());
    terminal.send(ESCAPE);
    let status = terminal.finish();
    assert_eq!(status.code(), Some(130), "{}", terminal.text());
    assert!(!file.exists());
    assert!(terminal.raw.contains(RESTORED_CURSOR));
    assert!(terminal.terminal_is_cooked_again());
}

#[test]
fn a_bare_command_on_a_terminal_opens_the_welcome_menu() {
    if system_configuration_exists() {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let mut terminal = Pty::start(Look::Plain, home.path(), &[]);
    terminal.expect("What would you like to do?");
    assert!(terminal.shows("Set up Sysora"), "{}", terminal.text());
    terminal.send("4");
    terminal.send(ENTER);
    let status = terminal.finish();
    assert_eq!(status.code(), Some(0), "{}", terminal.text());
    assert!(terminal.shows("Run sysora again whenever you want to set it up"));
    assert!(terminal.terminal_is_cooked_again());
}

#[test]
fn a_signal_ends_the_welcome_menu_with_nothing_written() {
    if system_configuration_exists() {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let mut terminal = Pty::start(Look::Plain, home.path(), &[]);
    terminal.expect("What would you like to do?");
    terminal.signal("INT");
    let status = terminal.finish();
    assert_eq!(status.code(), Some(130), "{}", terminal.text());
    assert!(terminal.terminal_is_cooked_again());
    assert!(!home.path().join(".config").exists());
}

#[test]
fn the_welcome_menu_can_start_the_setup() {
    if system_configuration_exists() {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let mut terminal = Pty::start(Look::Plain, home.path(), &[]);
    terminal.expect("What would you like to do?");
    terminal.send(ENTER);
    terminal.expect(QUESTIONS[0]);
    terminal.send(ESCAPE);
    let status = terminal.finish();
    assert_eq!(status.code(), Some(130), "{}", terminal.text());
    assert!(terminal.shows("Nothing was written"));
}

#[test]
fn the_welcome_menu_can_show_the_commands() {
    if system_configuration_exists() {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let mut terminal = Pty::start(Look::Plain, home.path(), &[]);
    terminal.expect("What would you like to do?");
    terminal.send("3");
    terminal.send(ENTER);
    let status = terminal.finish();
    assert_eq!(status.code(), Some(0), "{}", terminal.text());
    assert!(terminal.shows("Usage: sysora"), "{}", terminal.text());
    assert!(terminal.shows("Create a configuration file with a guided setup"));
}

#[test]
fn nothing_is_offered_once_a_configuration_exists() {
    let home = tempfile::tempdir().unwrap();
    let existing = home.path().join(".config/sysora/sysora.toml");
    fs::create_dir_all(existing.parent().unwrap()).unwrap();
    fs::write(&existing, "").unwrap();
    let mut terminal = Pty::start(Look::Plain, home.path(), &[]);
    let status = terminal.finish();
    assert_eq!(status.code(), Some(2), "{}", terminal.text());
    assert!(terminal.shows("Usage"), "{}", terminal.text());
    assert!(!terminal.shows("What would you like to do?"));
}

#[test]
fn nothing_is_offered_when_a_configuration_is_pointed_at() {
    let home = tempfile::tempdir().unwrap();
    let mut terminal = Pty::start_with(
        Look::Plain,
        home.path(),
        &[],
        &[("SYSORA_CONFIG", "/nonexistent/sysora.toml")],
    );
    let status = terminal.finish();
    assert_eq!(status.code(), Some(2), "{}", terminal.text());
    assert!(!terminal.shows("What would you like to do?"));
}

#[test]
fn a_command_with_arguments_never_opens_the_menu() {
    let home = tempfile::tempdir().unwrap();
    let mut terminal = Pty::start(Look::Plain, home.path(), &["version"]);
    let status = terminal.finish();
    assert_eq!(status.code(), Some(0), "{}", terminal.text());
    assert!(terminal.shows("sysora "));
    assert!(!terminal.shows("What would you like to do?"));
}
