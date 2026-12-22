#![doc = include_str!("../README.md")]

mod client;
mod credential;
mod lines;
mod policy;
mod request;
mod sse;

pub use client::{HttpClient, MAX_REQUEST_BYTES};
pub use credential::{resolve_optional, resolve_secret};
pub use lines::LineReader;
pub use policy::{check_url, encode_segment, host_header, is_loopback_host, join};
pub use request::{HeaderValue, Method, Request, Response};
pub use sse::{SseDecoder, SseEvent};
