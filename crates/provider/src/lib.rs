#![doc = include_str!("../README.md")]

mod audit;
mod budget;
mod capability;
mod class;
mod error;
mod fallback;
mod gate;
mod gateway;
mod limits;
mod message;
mod provider;
mod retry;
mod stream;

pub use audit::{AuditLog, AuditRecord, DEFAULT_CAPACITY as DEFAULT_AUDIT_CAPACITY, Outcome};
pub use budget::{
    Allowance, BYTES_PER_TOKEN, Budget, DEFAULT_OUTPUT_TOKENS, MINIMUM_OUTPUT_TOKENS, Reservation,
    SessionMeter, TOKENS_PER_MESSAGE, estimate_text_tokens, estimate_tokens,
};
pub use capability::{DeclaredCapabilities, Fact, ModelCapabilities};
pub use class::{DataClass, Sensitivity, UnknownName};
pub use error::{ErrorKind, ProviderError, looks_like_context_overflow, snippet};
pub use fallback::{FallbackError, FallbackPlan, MAX_FALLBACKS, Target};
pub use gate::{Blocked, Gate, GateError, Location, Reason, Refusal};
pub use gateway::{
    BuildError, Completion, EndpointSpec, Gateway, GatewayBuilder, Limits, MAX_CONCURRENT,
    MAX_RESPONSE_BYTES, MAX_TIMEOUT, MIN_RESPONSE_BYTES, Probe, RoleSpec,
};
pub use limits::{Permit, Semaphore};
pub use message::{
    FinishReason, Message, Part, PartCounts, Request, Response, ResponseFormat, Role, ToolCall,
    ToolChoice, ToolResult, ToolSpec, Usage,
};
pub use provider::{CallOptions, Cancel, Cleared, Health, Provider, Sink, StreamEvent};
pub use retry::{
    Clock, Jitter, MAX_ATTEMPTS, MAX_RETRY_AFTER, RetryError, RetryPolicy, SystemClock,
};
pub use stream::StreamAssembler;
