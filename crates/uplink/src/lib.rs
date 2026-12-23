#![doc = include_str!("../README.md")]

mod backoff;
mod clock;
mod dialer;
mod envelope;
mod error;
mod feed;
pub mod metric;
mod payload;
mod queue;
mod redact;
mod settings;
mod sink;
mod stats;
mod uplink;
mod worker;

pub use backoff::Backoff;
pub use clock::{Clock, OffsetClock, SystemClock};
pub use dialer::{Dialer, TlsDialer};
pub use error::UplinkError;
pub use feed::{CASES_PER_MINUTE, FeedSettings, HubOutbound, STATUS_SCHEMA};
pub use metric::HubVitals;
pub use redact::{Passthrough, Redactor, Strict};
pub use settings::UplinkSettings;
pub use sink::HubSink;
pub use stats::{LinkState, SpoolSnapshot, UplinkStats};
pub use uplink::{Parts, Uplink, start, start_from_config};
