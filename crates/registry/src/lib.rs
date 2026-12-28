#![doc = include_str!("../README.md")]

mod archive;
mod cache;
mod error;
mod fetch;
#[cfg(feature = "http")]
mod http;
mod limits;
mod pull;
mod revision;
mod source;

pub use archive::unpack;
pub use cache::Cache;
pub use error::PullError;
pub use fetch::{DirFetcher, Fetcher, copy_capped};
#[cfg(feature = "http")]
pub use http::{HttpFetcher, MAX_REDIRECTS};
pub use limits::{Limits, MANIFEST_LIMIT, SIGNATURE_LIMIT};
pub use pull::{Origin, PullOptions, Pulled, pull_archive, pull_directory, pull_remote, stage};
pub use revision::pinned_revision;
pub use source::{Remote, Source};
