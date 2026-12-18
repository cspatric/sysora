use std::fmt;
use std::time::Duration;

use serde::Serialize;
use sysora_secret::Redactor;
use thiserror::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    Unreachable,
    Timeout,
    Cancelled,
    Unauthorized,
    NotFound,
    RateLimited,
    Unavailable,
    BadRequest,
    ContextExceeded,
    Filtered,
    InvalidResponse,
    ResponseTooLarge,
    Unsupported,
    Credential,
    Misconfigured,
    EgressRefused,
    BudgetExceeded,
    Busy,
}

impl ErrorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unreachable => "unreachable",
            Self::Timeout => "timeout",
            Self::Cancelled => "cancelled",
            Self::Unauthorized => "unauthorized",
            Self::NotFound => "not_found",
            Self::RateLimited => "rate_limited",
            Self::Unavailable => "unavailable",
            Self::BadRequest => "bad_request",
            Self::ContextExceeded => "context_exceeded",
            Self::Filtered => "filtered",
            Self::InvalidResponse => "invalid_response",
            Self::ResponseTooLarge => "response_too_large",
            Self::Unsupported => "unsupported",
            Self::Credential => "credential",
            Self::Misconfigured => "misconfigured",
            Self::EgressRefused => "egress_refused",
            Self::BudgetExceeded => "budget_exceeded",
            Self::Busy => "busy",
        }
    }

    pub fn retryable(self) -> bool {
        matches!(self, Self::Unreachable | Self::Timeout | Self::RateLimited | Self::Unavailable)
    }

    pub fn falls_back(self) -> bool {
        self.retryable()
    }
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, Error)]
#[error("{kind}: {message}")]
pub struct ProviderError {
    kind: ErrorKind,
    message: String,
    status: Option<u16>,
    retry_after: Option<Duration>,
}

impl ProviderError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into(), status: None, retry_after: None }
    }

    #[must_use]
    pub fn with_status(mut self, status: u16) -> Self {
        self.status = Some(status);
        self
    }

    #[must_use]
    pub fn with_retry_after(mut self, wait: Option<Duration>) -> Self {
        self.retry_after = wait;
        self
    }

    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn status(&self) -> Option<u16> {
        self.status
    }

    pub fn retry_after(&self) -> Option<Duration> {
        self.retry_after
    }

    #[must_use]
    pub fn redacted(mut self, redactor: &Redactor) -> Self {
        let message = redactor.redact(&self.message).into_owned();
        self.message = message;
        self
    }

    pub fn from_status(status: u16, snippet: &str, retry_after: Option<Duration>) -> Self {
        let (kind, message) = match status {
            401 | 403 => (
                ErrorKind::Unauthorized,
                format!("the endpoint rejected the credential (HTTP {status})"),
            ),
            404 => {
                (ErrorKind::NotFound, with_snippet("the endpoint or model was not found", snippet))
            }
            408 => (ErrorKind::Timeout, with_snippet("the endpoint timed out", snippet)),
            429 => (ErrorKind::RateLimited, with_snippet("the endpoint is rate limiting", snippet)),
            413 => (ErrorKind::ContextExceeded, with_snippet("the request is too large", snippet)),
            400 | 422 if looks_like_context_overflow(snippet) => (
                ErrorKind::ContextExceeded,
                with_snippet("the request does not fit the context window", snippet),
            ),
            400..=499 => (
                ErrorKind::BadRequest,
                with_snippet(&format!("the endpoint refused the request (HTTP {status})"), snippet),
            ),
            500..=599 => (
                ErrorKind::Unavailable,
                with_snippet(&format!("the endpoint failed (HTTP {status})"), snippet),
            ),
            _ => (
                ErrorKind::InvalidResponse,
                format!("the endpoint answered with an unexpected status (HTTP {status})"),
            ),
        };
        Self { kind, message, status: Some(status), retry_after }
    }
}

fn with_snippet(summary: &str, snippet: &str) -> String {
    if snippet.is_empty() { summary.to_owned() } else { format!("{summary}: {snippet}") }
}

pub fn looks_like_context_overflow(text: &str) -> bool {
    let lowered = text.to_ascii_lowercase();
    [
        "context length",
        "context window",
        "maximum context",
        "context_length_exceeded",
        "prompt is too long",
        "input is too long",
        "too many tokens",
        "token limit",
        "exceeds the available context",
    ]
    .iter()
    .any(|marker| lowered.contains(marker))
}

pub fn snippet(bytes: &[u8], limit: usize) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut cleaned = String::new();
    let mut pending_space = false;
    for character in text.chars() {
        if character.is_control() || character.is_whitespace() {
            pending_space = !cleaned.is_empty();
            continue;
        }
        if pending_space {
            cleaned.push(' ');
            pending_space = false;
        }
        cleaned.push(character);
        if cleaned.chars().count() > limit {
            break;
        }
    }
    if cleaned.chars().count() > limit {
        let kept: String = cleaned.chars().take(limit).collect();
        format!("{kept}...")
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sysora_secret::{Redactor, Secret};

    use super::{ErrorKind, ProviderError, looks_like_context_overflow, snippet};

    #[test]
    fn statuses_map_to_the_closed_taxonomy() {
        let cases = [
            (401, ErrorKind::Unauthorized),
            (403, ErrorKind::Unauthorized),
            (404, ErrorKind::NotFound),
            (408, ErrorKind::Timeout),
            (413, ErrorKind::ContextExceeded),
            (429, ErrorKind::RateLimited),
            (400, ErrorKind::BadRequest),
            (422, ErrorKind::BadRequest),
            (500, ErrorKind::Unavailable),
            (503, ErrorKind::Unavailable),
            (529, ErrorKind::Unavailable),
            (302, ErrorKind::InvalidResponse),
        ];
        for (status, kind) in cases {
            let error = ProviderError::from_status(status, "", None);
            assert_eq!(error.kind(), kind, "{status}");
            assert_eq!(error.status(), Some(status));
        }
    }

    #[test]
    fn a_rejected_credential_never_repeats_what_the_endpoint_said() {
        let error =
            ProviderError::from_status(401, "Incorrect API key provided: sk-abc***wxyz", None);
        assert!(!error.to_string().contains("sk-abc"), "{error}");
        assert!(error.message().contains("HTTP 401"));
    }

    #[test]
    fn a_context_overflow_is_told_apart_from_a_bad_request() {
        let error = ProviderError::from_status(400, "maximum context length is 8192 tokens", None);
        assert_eq!(error.kind(), ErrorKind::ContextExceeded);
        assert!(looks_like_context_overflow("The prompt is too long"));
        assert!(looks_like_context_overflow("Input is too long for requested model."));
        assert!(!looks_like_context_overflow("unknown parameter temperature"));
    }

    #[test]
    fn only_transient_failures_are_retried_or_fall_back() {
        let transient = [
            ErrorKind::Unreachable,
            ErrorKind::Timeout,
            ErrorKind::RateLimited,
            ErrorKind::Unavailable,
        ];
        let permanent = [
            ErrorKind::Cancelled,
            ErrorKind::Unauthorized,
            ErrorKind::NotFound,
            ErrorKind::BadRequest,
            ErrorKind::ContextExceeded,
            ErrorKind::Filtered,
            ErrorKind::InvalidResponse,
            ErrorKind::ResponseTooLarge,
            ErrorKind::Unsupported,
            ErrorKind::Credential,
            ErrorKind::Misconfigured,
            ErrorKind::EgressRefused,
            ErrorKind::BudgetExceeded,
            ErrorKind::Busy,
        ];
        assert!(transient.iter().all(|kind| kind.retryable() && kind.falls_back()));
        assert!(permanent.iter().all(|kind| !kind.retryable() && !kind.falls_back()));
    }

    #[test]
    fn a_snippet_is_one_bounded_clean_line() {
        assert_eq!(snippet(b"  a\n\tb\x07  c ", 100), "a b c");
        assert_eq!(snippet(b"abcdefghij", 4), "abcd...");
        assert_eq!(snippet(&[0xff, b'o', b'k'], 100), "\u{fffd}ok");
        assert_eq!(snippet(b"", 10), "");
        assert_eq!(snippet("ação".as_bytes(), 3), "açã...");
    }

    #[test]
    fn redaction_removes_a_known_secret_from_the_message() {
        let mut redactor = Redactor::new();
        redactor.watch(&Secret::from_text("sk-live-0123456789"));
        let error = ProviderError::new(ErrorKind::BadRequest, "echo sk-live-0123456789 done")
            .with_retry_after(Some(Duration::from_secs(2)))
            .redacted(&redactor);
        assert_eq!(error.message(), "echo [redacted] done");
        assert_eq!(error.retry_after(), Some(Duration::from_secs(2)));
    }
}
