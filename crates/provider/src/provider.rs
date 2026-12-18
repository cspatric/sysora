use std::fmt;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Serialize;

use crate::capability::ModelCapabilities;
use crate::error::{ErrorKind, ProviderError};
use crate::message::{FinishReason, Request, Response, Usage};

#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    pub fn check(&self) -> Result<(), ProviderError> {
        if self.is_cancelled() {
            Err(ProviderError::new(ErrorKind::Cancelled, "the request was cancelled"))
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Debug)]
pub struct CallOptions {
    pub timeout: Duration,
    pub max_response_bytes: usize,
    pub cancel: Cancel,
}

impl CallOptions {
    pub fn new(timeout: Duration, max_response_bytes: usize) -> Self {
        Self { timeout, max_response_bytes, cancel: Cancel::new() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Health {
    pub latency_millis: u64,
    pub model_available: Option<bool>,
}

#[derive(Debug)]
pub struct Cleared<'a> {
    request: &'a Request,
    model: &'a str,
}

impl<'a> Cleared<'a> {
    pub(crate) fn new(request: &'a Request, model: &'a str) -> Self {
        Self { request, model }
    }

    pub fn request(&self) -> &Request {
        self.request
    }

    pub fn model(&self) -> &str {
        self.model
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum StreamEvent {
    Text(String),
    ToolCallStart { index: usize, id: String, name: String },
    ToolCallArguments { index: usize, fragment: String },
    Usage(Usage),
    Finish(FinishReason),
}

pub type Sink<'a> = &'a mut dyn FnMut(&StreamEvent) -> ControlFlow<()>;

pub trait Provider: Send + Sync + fmt::Debug {
    fn kind(&self) -> &'static str;

    fn health(&self, model: &str, options: &CallOptions) -> Result<Health, ProviderError>;

    fn discover(
        &self,
        model: &str,
        options: &CallOptions,
    ) -> Result<ModelCapabilities, ProviderError>;

    fn complete(
        &self,
        call: &Cleared<'_>,
        options: &CallOptions,
    ) -> Result<Response, ProviderError>;

    fn can_stream(&self) -> bool {
        false
    }

    fn stream(
        &self,
        call: &Cleared<'_>,
        options: &CallOptions,
        sink: Sink<'_>,
    ) -> Result<Response, ProviderError> {
        let _ = (call, options, sink);
        Err(ProviderError::new(ErrorKind::Unsupported, "this provider does not stream"))
    }
}

#[cfg(test)]
mod tests {
    use super::Cancel;
    use crate::error::ErrorKind;

    #[test]
    fn a_cancel_flag_is_shared_between_clones() {
        let cancel = Cancel::new();
        let copy = cancel.clone();
        assert!(cancel.check().is_ok());
        copy.cancel();
        assert!(cancel.is_cancelled());
        assert_eq!(cancel.check().unwrap_err().kind(), ErrorKind::Cancelled);
    }
}
