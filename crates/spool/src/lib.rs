#![doc = include_str!("../README.md")]

mod config;
mod crc;
mod error;
mod spool;

pub use config::{MIN_SEGMENTS, SpoolConfig};
pub use error::SpoolError;
pub use spool::{Entry, Spool, Stats};
