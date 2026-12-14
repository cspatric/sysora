#![allow(clippy::unwrap_used)]

use std::fs::File;
use std::os::fd::OwnedFd;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{Mode, OFlags, open};
use rustix::io::{read, write};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{LocalModes, Winsize, tcgetattr, tcsetwinsize};
use sysora_prompt::testing::Screen;
use sysora_prompt::{
    Capabilities, Choice, Key, PromptError, Prompter, Select, Size, SystemTerminal, Terminal,
};

const PATIENCE: Duration = Duration::from_secs(5);
const HIDE_CURSOR: &str = "\u{1b}[?25l";
const SHOW_CURSOR: &str = "\u{1b}[0m\u{1b}[?25h";

struct Pty {
    master: OwnedFd,
    slave: OwnedFd,
}

impl Pty {
    fn new() -> Self {
        let master =
            openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC).unwrap();
        grantpt(&master).unwrap();
        unlockpt(&master).unwrap();
        let name = ptsname(&master, Vec::new()).unwrap();
        let slave =
            open(name.as_c_str(), OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC, Mode::empty())
                .unwrap();
        Self { master, slave }
    }

    fn terminal(&self) -> SystemTerminal {
        let input = self.slave.try_clone().unwrap();
        let output = File::from(self.slave.try_clone().unwrap());
        SystemTerminal::from_fds(input, output, Capabilities::plain()).unwrap()
    }

    fn type_bytes(&self, bytes: &[u8]) {
        let mut sent = 0;
        while sent < bytes.len() {
            sent += write(&self.master, &bytes[sent..]).unwrap();
        }
    }

    fn output(&self, wait: Duration) -> String {
        let mut collected = Vec::new();
        let deadline = Instant::now() + wait;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let timeout = Timespec {
                tv_sec: remaining.as_secs().try_into().unwrap(),
                tv_nsec: remaining.subsec_nanos().into(),
            };
            let mut watched = [PollFd::new(&self.master, PollFlags::IN)];
            if poll(&mut watched, Some(&timeout)).unwrap() == 0 {
                break;
            }
            let mut buffer = [0_u8; 4096];
            match read(&self.master, &mut buffer[..]) {
                Ok(0) | Err(_) => break,
                Ok(count) => collected.extend_from_slice(&buffer[..count]),
            }
        }
        String::from_utf8_lossy(&collected).into_owned()
    }

    fn output_until(&self, needle: &str) -> String {
        let deadline = Instant::now() + PATIENCE;
        let mut text = String::new();
        while !text.contains(needle) && Instant::now() < deadline {
            text.push_str(&self.output(Duration::from_millis(100)));
        }
        text
    }
}

#[test]
fn the_terminal_is_raw_while_it_is_open_and_restored_when_it_is_dropped() {
    let pty = Pty::new();
    let cooked = LocalModes::ICANON | LocalModes::ECHO | LocalModes::ISIG | LocalModes::IEXTEN;
    let before = tcgetattr(&pty.slave).unwrap();
    assert!(before.local_modes.contains(cooked));

    let terminal = pty.terminal();
    let during = tcgetattr(&pty.slave).unwrap();
    assert!(!during.local_modes.intersects(cooked), "{:?}", during.local_modes);

    drop(terminal);
    let after = tcgetattr(&pty.slave).unwrap();
    assert_eq!(after.local_modes, before.local_modes);
}

#[test]
fn bytes_typed_on_the_other_side_become_keys() {
    let pty = Pty::new();
    let mut terminal = pty.terminal();
    pty.type_bytes(b"a\x1b[A\r");
    let keys: Vec<Option<Key>> =
        (0..3).map(|_| terminal.read_key(Some(PATIENCE)).unwrap()).collect();
    assert_eq!(keys, [Some(Key::Char('a')), Some(Key::Up), Some(Key::Enter)]);
}

#[test]
fn a_lone_escape_is_reported_after_a_short_wait() {
    let pty = Pty::new();
    let mut terminal = pty.terminal();
    pty.type_bytes(b"\x1b");
    let started = Instant::now();
    assert_eq!(terminal.read_key(Some(PATIENCE)).unwrap(), Some(Key::Escape));
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn control_c_arrives_as_a_key_and_does_not_signal_anything() {
    let pty = Pty::new();
    let mut terminal = pty.terminal();
    pty.type_bytes(&[0x03]);
    assert_eq!(terminal.read_key(Some(PATIENCE)).unwrap(), Some(Key::Ctrl('c')));
}

#[test]
fn no_key_before_the_timeout_is_none() {
    let pty = Pty::new();
    let mut terminal = pty.terminal();
    let started = Instant::now();
    assert_eq!(terminal.read_key(Some(Duration::from_millis(120))).unwrap(), None);
    assert!(started.elapsed() >= Duration::from_millis(120));
}

#[test]
fn text_reaches_the_other_side_and_the_cursor_comes_back_when_the_terminal_is_dropped() {
    let pty = Pty::new();
    let mut terminal = pty.terminal();
    terminal.write_str("hello").unwrap();
    terminal.flush().unwrap();
    let shown = pty.output_until("hello");
    assert!(shown.starts_with(HIDE_CURSOR), "{shown:?}");
    assert!(shown.ends_with("hello"), "{shown:?}");

    drop(terminal);
    let rest = pty.output_until(SHOW_CURSOR);
    assert!(rest.contains(SHOW_CURSOR), "{rest:?}");
}

#[test]
fn the_size_follows_the_window_and_falls_back_to_the_default() {
    let pty = Pty::new();
    let terminal = pty.terminal();
    assert_eq!(terminal.size(), Size::DEFAULT);
    let window = Winsize { ws_row: 30, ws_col: 100, ws_xpixel: 0, ws_ypixel: 0 };
    tcsetwinsize(&pty.master, window).unwrap();
    assert_eq!(terminal.size(), Size { columns: 100, rows: 30 });
}

#[test]
fn discarding_input_drops_what_was_typed_ahead() {
    let pty = Pty::new();
    let mut terminal = pty.terminal();
    pty.type_bytes(b"abc");
    terminal.discard_input();
    assert_eq!(terminal.read_key(Some(Duration::from_millis(150))).unwrap(), None);
}

#[test]
fn an_interrupt_flag_ends_a_pending_read() {
    let pty = Pty::new();
    let flag = Arc::new(AtomicBool::new(false));
    let mut terminal = pty.terminal().with_interrupt(Arc::clone(&flag));
    let raiser = thread::spawn(move || {
        thread::sleep(Duration::from_millis(100));
        flag.store(true, Ordering::Release);
    });
    let result = terminal.read_key(Some(PATIENCE));
    raiser.join().unwrap();
    assert!(matches!(result, Err(PromptError::Interrupted)), "{result:?}");
}

#[test]
fn a_closed_other_side_ends_the_read_with_an_error() {
    let pty = Pty::new();
    let mut terminal = pty.terminal();
    let Pty { master, slave } = pty;
    drop(master);
    let result = terminal.read_key(Some(PATIENCE));
    assert!(result.is_err(), "{result:?}");
    drop(slave);
}

#[test]
fn something_that_is_not_a_terminal_is_refused() {
    let input = OwnedFd::from(File::open("/dev/null").unwrap());
    let output = File::options().write(true).open("/dev/null").unwrap();
    let error = SystemTerminal::from_fds(input, output, Capabilities::plain()).unwrap_err();
    assert!(matches!(error, PromptError::Io(_)), "{error:?}");
}

#[test]
fn a_select_runs_end_to_end_over_a_real_pseudo_terminal() {
    let pty = Pty::new();
    let mut session = Prompter::new(pty.terminal());
    pty.type_bytes(b"\x1b[B\r");
    let choices = [Choice::new("every 2 seconds"), Choice::new("every 10 seconds")];
    let index = session.select(Select::new("How often?", &choices)).unwrap();
    assert_eq!(index, 1);

    drop(session);
    let mut screen = Screen::new(80);
    screen.write(&pty.output(Duration::from_millis(300)));
    assert_eq!(screen.lines(), ["o  How often?", "|  every 10 seconds", "|"]);
}
