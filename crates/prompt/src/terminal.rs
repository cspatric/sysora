use std::time::Duration;

use crate::capabilities::Capabilities;
use crate::error::PromptError;
use crate::key::Key;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub columns: u16,
    pub rows: u16,
}

impl Size {
    pub const DEFAULT: Self = Self { columns: 80, rows: 24 };

    pub fn columns(self) -> usize {
        usize::from(self.columns)
    }

    pub fn rows(self) -> usize {
        usize::from(self.rows)
    }
}

pub trait Terminal {
    fn capabilities(&self) -> &Capabilities;

    fn size(&self) -> Size;

    fn write_str(&mut self, text: &str) -> Result<(), PromptError>;

    fn flush(&mut self) -> Result<(), PromptError>;

    fn read_key(&mut self, timeout: Option<Duration>) -> Result<Option<Key>, PromptError>;

    fn discard_input(&mut self) {}
}

impl<T: Terminal + ?Sized> Terminal for &mut T {
    fn capabilities(&self) -> &Capabilities {
        (**self).capabilities()
    }

    fn size(&self) -> Size {
        (**self).size()
    }

    fn write_str(&mut self, text: &str) -> Result<(), PromptError> {
        (**self).write_str(text)
    }

    fn flush(&mut self) -> Result<(), PromptError> {
        (**self).flush()
    }

    fn read_key(&mut self, timeout: Option<Duration>) -> Result<Option<Key>, PromptError> {
        (**self).read_key(timeout)
    }

    fn discard_input(&mut self) {
        (**self).discard_input();
    }
}
