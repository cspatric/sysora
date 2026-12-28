#![doc = include_str!("../README.md")]

mod banner;
mod capabilities;
mod error;
mod key;
mod live;
mod prompter;
mod style;
mod system;
mod terminal;
mod text;
mod theme;
mod widgets;

pub mod testing;

pub use capabilities::{Capabilities, ColorSupport};
pub use error::PromptError;
pub use key::{Key, KeyDecoder};
pub use prompter::Prompter;
pub use style::{Color, Painter, Style};
pub use system::SystemTerminal;
pub use terminal::{Size, Terminal};
pub use text::{char_width, pad, strip_ansi, truncate, visible_width, wrap};
pub use theme::{Symbols, Theme};
pub use widgets::{Choice, Confirm, HIDDEN_LIMIT, Hidden, Input, MultiSelect, Select, Validator};
pub use zeroize::Zeroizing;
