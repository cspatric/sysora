use std::collections::VecDeque;
use std::fmt;
use std::fs::File;
use std::io::{self, Write};
use std::os::fd::OwnedFd;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::{Errno, read};
use rustix::stdio::{stdin, stdout};
use rustix::termios::{
    LocalModes, OptionalActions, QueueSelector, SpecialCodeIndex, Termios, isatty, tcflush,
    tcgetattr, tcgetwinsize, tcsetattr,
};

use crate::capabilities::Capabilities;
use crate::error::PromptError;
use crate::key::{Key, KeyDecoder};
use crate::terminal::{Size, Terminal};

const ESCAPE_WAIT: Duration = Duration::from_millis(40);
const SIGNAL_TICK: Duration = Duration::from_millis(200);
const READ_BUFFER: usize = 64;
const HIDE_CURSOR: &str = "\u{1b}[?25l";
const RESTORE: &str = "\u{1b}[0m\u{1b}[?25h";

pub struct SystemTerminal {
    input: OwnedFd,
    output: File,
    capabilities: Capabilities,
    saved: Termios,
    decoder: KeyDecoder,
    queue: VecDeque<Key>,
    interrupted: Arc<AtomicBool>,
}

impl fmt::Debug for SystemTerminal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SystemTerminal")
            .field("capabilities", &self.capabilities)
            .field("pending_keys", &self.queue.len())
            .finish_non_exhaustive()
    }
}

impl SystemTerminal {
    pub fn is_interactive() -> bool {
        isatty(stdin()) && isatty(stdout())
    }

    pub fn open(animate: bool) -> Result<Self, PromptError> {
        if !Self::is_interactive() {
            return Err(PromptError::NotInteractive);
        }
        let capabilities = Capabilities::detect(|name| std::env::var(name).ok(), true, animate);
        let input = stdin().try_clone_to_owned()?;
        let output = File::from(stdout().try_clone_to_owned()?);
        Self::from_fds(input, output, capabilities)
    }

    pub fn from_fds(
        input: OwnedFd,
        output: File,
        capabilities: Capabilities,
    ) -> Result<Self, PromptError> {
        let saved = tcgetattr(&input).map_err(io::Error::from)?;
        let mut mode = saved.clone();
        mode.local_modes
            .remove(LocalModes::ICANON | LocalModes::ECHO | LocalModes::ISIG | LocalModes::IEXTEN);
        mode.special_codes[SpecialCodeIndex::VMIN] = 1;
        mode.special_codes[SpecialCodeIndex::VTIME] = 0;
        tcsetattr(&input, OptionalActions::Drain, &mode).map_err(io::Error::from)?;
        let mut terminal = Self {
            input,
            output,
            capabilities,
            saved,
            decoder: KeyDecoder::new(),
            queue: VecDeque::new(),
            interrupted: Arc::new(AtomicBool::new(false)),
        };
        terminal.write_str(HIDE_CURSOR)?;
        terminal.flush()?;
        Ok(terminal)
    }

    #[must_use]
    pub fn with_interrupt(mut self, flag: Arc<AtomicBool>) -> Self {
        self.interrupted = flag;
        self
    }

    fn wait_readable(&self, wait: Duration) -> Result<bool, PromptError> {
        let timeout = Timespec {
            tv_sec: wait.as_secs().try_into().unwrap_or(i64::MAX),
            tv_nsec: wait.subsec_nanos().into(),
        };
        let mut descriptors = [PollFd::new(&self.input, PollFlags::IN)];
        match poll(&mut descriptors, Some(&timeout)) {
            Ok(_) => Ok(!descriptors[0].revents().is_empty()),
            Err(Errno::INTR) => Ok(false),
            Err(error) => Err(io::Error::from(error).into()),
        }
    }

    fn next_wait(&self, deadline: Option<Instant>) -> Duration {
        let mut wait = SIGNAL_TICK;
        if let Some(deadline) = deadline {
            wait = wait.min(deadline.saturating_duration_since(Instant::now()));
        }
        if self.decoder.is_pending() {
            wait = wait.min(ESCAPE_WAIT);
        }
        wait
    }

    fn fill(&mut self) -> Result<(), PromptError> {
        let mut buffer = [0_u8; READ_BUFFER];
        match read(&self.input, &mut buffer[..]) {
            Ok(0) => Err(PromptError::EndOfInput),
            Ok(count) => {
                self.decoder.feed(&buffer[..count], &mut self.queue);
                Ok(())
            }
            Err(Errno::INTR | Errno::AGAIN) => Ok(()),
            Err(error) => Err(io::Error::from(error).into()),
        }
    }
}

impl Terminal for SystemTerminal {
    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    fn size(&self) -> Size {
        match tcgetwinsize(&self.output) {
            Ok(size) if size.ws_col > 0 && size.ws_row > 0 => {
                Size { columns: size.ws_col, rows: size.ws_row }
            }
            _ => Size::DEFAULT,
        }
    }

    fn write_str(&mut self, text: &str) -> Result<(), PromptError> {
        self.output.write_all(text.as_bytes())?;
        Ok(())
    }

    fn flush(&mut self) -> Result<(), PromptError> {
        self.output.flush()?;
        Ok(())
    }

    fn read_key(&mut self, timeout: Option<Duration>) -> Result<Option<Key>, PromptError> {
        let deadline = timeout.map(|wait| Instant::now() + wait);
        loop {
            if let Some(key) = self.queue.pop_front() {
                return Ok(Some(key));
            }
            if self.interrupted.load(Ordering::Relaxed) {
                return Err(PromptError::Interrupted);
            }
            if self.wait_readable(self.next_wait(deadline))? {
                self.fill()?;
            } else if self.decoder.is_pending() {
                self.decoder.flush(&mut self.queue);
            } else if deadline.is_some_and(|limit| Instant::now() >= limit) {
                return Ok(None);
            }
        }
    }

    fn discard_input(&mut self) {
        self.queue.clear();
        self.decoder = KeyDecoder::new();
        let _ = tcflush(&self.input, QueueSelector::IFlush);
    }
}

impl Drop for SystemTerminal {
    fn drop(&mut self) {
        let _ = self.output.write_all(RESTORE.as_bytes());
        let _ = self.output.flush();
        let _ = tcsetattr(&self.input, OptionalActions::Drain, &self.saved);
    }
}
