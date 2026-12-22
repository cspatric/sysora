use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use serde::Serialize;
use sysora_harness::{
    LanguageModel, ModelCall, ModelError, ModelRequest, ModelResponse, Part, Role, Stop, Usage,
};
use sysora_provider::{
    Cancel, Completion, ErrorKind, FinishReason, Gateway, Message, ProviderError, Request,
    ResponseFormat, Sensitivity, ToolChoice,
};
use sysora_tool::CancelToken;

use crate::error::CoderError;
use crate::util::{clean, clip};

pub const MAX_REPLY_BYTES: usize = 16 * 1024;
pub const CANCEL_POLL: Duration = Duration::from_millis(20);

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TargetFacts {
    pub provider: String,
    pub model: String,
    pub reachable: bool,
    pub tool_calling: Option<bool>,
    pub context_window: Option<u32>,
    pub max_output_tokens: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Discovery {
    pub targets: Vec<TargetFacts>,
}

impl Discovery {
    pub fn max_output_tokens(&self) -> Option<u32> {
        self.targets.iter().filter_map(|target| target.max_output_tokens).min()
    }

    pub fn context_window(&self) -> Option<u32> {
        self.targets.iter().filter_map(|target| target.context_window).min()
    }

    pub fn without_confirmed_tool_calling(&self) -> Option<&TargetFacts> {
        self.targets.iter().find(|target| target.tool_calling != Some(true))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FaultKind {
    Unreachable,
    Timeout,
    Cancelled,
    Unauthorized,
    RateLimited,
    Unavailable,
    ContextExceeded,
    Refused,
    InvalidResponse,
    EgressRefused,
    BudgetExceeded,
    Misconfigured,
    Unsupported,
}

impl FaultKind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Unreachable => "unreachable",
            Self::Timeout => "timeout",
            Self::Cancelled => "cancelled",
            Self::Unauthorized => "unauthorized",
            Self::RateLimited => "rate_limited",
            Self::Unavailable => "unavailable",
            Self::ContextExceeded => "context_exceeded",
            Self::Refused => "refused",
            Self::InvalidResponse => "invalid_response",
            Self::EgressRefused => "egress_refused",
            Self::BudgetExceeded => "budget_exceeded",
            Self::Misconfigured => "misconfigured",
            Self::Unsupported => "unsupported",
        }
    }

    pub const fn of(kind: ErrorKind) -> Self {
        match kind {
            ErrorKind::Unreachable => Self::Unreachable,
            ErrorKind::Timeout => Self::Timeout,
            ErrorKind::Cancelled => Self::Cancelled,
            ErrorKind::Unauthorized | ErrorKind::Credential => Self::Unauthorized,
            ErrorKind::RateLimited | ErrorKind::Busy => Self::RateLimited,
            ErrorKind::Unavailable => Self::Unavailable,
            ErrorKind::ContextExceeded => Self::ContextExceeded,
            ErrorKind::Filtered => Self::Refused,
            ErrorKind::InvalidResponse | ErrorKind::ResponseTooLarge | ErrorKind::BadRequest => {
                Self::InvalidResponse
            }
            ErrorKind::EgressRefused => Self::EgressRefused,
            ErrorKind::BudgetExceeded => Self::BudgetExceeded,
            ErrorKind::NotFound | ErrorKind::Misconfigured => Self::Misconfigured,
            ErrorKind::Unsupported => Self::Unsupported,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Fault {
    pub kind: FaultKind,
    pub message: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ModelStats {
    pub calls: u32,
    pub attempts: u32,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cutoffs: u32,
    pub refusals: u32,
    pub fallbacks: u32,
    pub truncated_replies: u32,
    pub served_by: Option<(String, String)>,
    pub last_fault: Option<Fault>,
}

pub type SharedStats = Arc<Mutex<ModelStats>>;

pub fn new_stats() -> SharedStats {
    Arc::new(Mutex::new(ModelStats::default()))
}

fn lock(stats: &SharedStats) -> MutexGuard<'_, ModelStats> {
    stats.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn discover(gateway: &Gateway, role: &str, cancel: &Cancel) -> Result<Discovery, CoderError> {
    let plan = gateway.plan(role).ok_or_else(|| {
        CoderError::Session(format!("no provider is configured for the role {role}"))
    })?;
    let mut targets = Vec::new();
    for target in plan.targets() {
        let probe = gateway
            .probe(&target.provider, cancel)
            .map_err(|error| CoderError::Session(clip(&error.to_string(), 200)))?;
        targets.push(TargetFacts {
            provider: probe.provider.clone(),
            model: probe.model.clone(),
            reachable: probe.health.is_ok(),
            tool_calling: probe.capabilities.tool_calling.value(),
            context_window: probe.capabilities.context_window.value(),
            max_output_tokens: probe.capabilities.max_output_tokens.value(),
        });
    }
    Ok(Discovery { targets })
}

#[derive(Debug)]
pub struct GatewayModel {
    gateway: Arc<Gateway>,
    role: String,
    instructions: String,
    label: Sensitivity,
    stats: SharedStats,
}

impl GatewayModel {
    pub fn new(
        gateway: Arc<Gateway>,
        role: &str,
        instructions: &str,
        label: Sensitivity,
        stats: SharedStats,
    ) -> Self {
        Self { gateway, role: role.to_owned(), instructions: instructions.to_owned(), label, stats }
    }

    pub fn convert(&self, request: &ModelRequest) -> Request {
        convert(request, &self.instructions, self.label)
    }

    fn complete_with(
        &self,
        request: &Request,
        token: &CancelToken,
    ) -> Result<Completion, ProviderError> {
        let cancel = Cancel::new();
        let finished = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| {
                while !finished.load(Ordering::Acquire) {
                    if token.is_cancelled() {
                        cancel.cancel();
                        break;
                    }
                    thread::sleep(CANCEL_POLL);
                }
            });
            let result = self.gateway.complete(&self.role, request, &cancel);
            finished.store(true, Ordering::Release);
            result
        })
    }

    fn fail(&self, error: &ProviderError) -> ModelError {
        let kind = FaultKind::of(error.kind());
        let message = clean(error.message(), 200);
        {
            let mut stats = lock(&self.stats);
            stats.calls += 1;
            if kind == FaultKind::Refused {
                stats.refusals += 1;
            }
            stats.last_fault = Some(Fault { kind, message: message.clone() });
        }
        match error.kind() {
            ErrorKind::Cancelled => ModelError::Cancelled,
            ErrorKind::Timeout => ModelError::Timeout,
            ErrorKind::Unauthorized | ErrorKind::Credential => ModelError::Authentication,
            ErrorKind::ContextExceeded => ModelError::ContextExceeded,
            ErrorKind::Filtered => ModelError::ContentFiltered,
            ErrorKind::RateLimited | ErrorKind::Busy => ModelError::RateLimited {
                retry_after: error.retry_after().unwrap_or(Duration::from_secs(1)),
            },
            ErrorKind::BadRequest
            | ErrorKind::Unsupported
            | ErrorKind::EgressRefused
            | ErrorKind::BudgetExceeded
            | ErrorKind::Misconfigured
            | ErrorKind::NotFound => ModelError::InvalidRequest(message),
            _ => ModelError::Unavailable(message),
        }
    }

    fn accept(
        &self,
        completion: &Completion,
        names: &BTreeMap<String, String>,
    ) -> Result<ModelResponse, ModelError> {
        let response = &completion.response;
        let (mut input, output) = (
            u64::from(response.usage.input_tokens.unwrap_or_default()),
            u64::from(response.usage.output_tokens.unwrap_or_default()),
        );
        if input == 0 && output == 0 {
            input = completion.tokens_charged;
        }
        let number = {
            let mut stats = lock(&self.stats);
            stats.calls += 1;
            stats.attempts += completion.attempts;
            stats.input_tokens += input;
            stats.output_tokens += output;
            if completion.fell_back_from.is_some() {
                stats.fallbacks += 1;
            }
            stats.served_by = Some((completion.provider.clone(), completion.model.clone()));
            stats.last_fault = None;
            match response.finish {
                FinishReason::Length => stats.cutoffs += 1,
                FinishReason::Filtered => stats.refusals += 1,
                _ => {}
            }
            stats.calls
        };
        if response.finish == FinishReason::Filtered {
            lock(&self.stats).last_fault = Some(Fault {
                kind: FaultKind::Refused,
                message: "the answer was withheld by a content filter".to_owned(),
            });
            return Err(ModelError::ContentFiltered);
        }
        let mut text = response.text();
        if text.len() > MAX_REPLY_BYTES {
            text = clip(&text, MAX_REPLY_BYTES);
            lock(&self.stats).truncated_replies += 1;
        }
        let calls: Vec<ModelCall> = response
            .tool_calls()
            .enumerate()
            .map(|(index, call)| ModelCall {
                id: format!("c{number}-{index}"),
                tool: names.get(&call.name).unwrap_or(&call.name).clone(),
                arguments: call.arguments.clone(),
            })
            .collect();
        let stop = if !calls.is_empty() {
            Stop::ToolUse
        } else if response.finish == FinishReason::Length {
            Stop::MaxTokens
        } else {
            Stop::EndTurn
        };
        Ok(ModelResponse {
            text,
            calls,
            usage: Usage { input_tokens: input, output_tokens: output },
            stop,
        })
    }
}

pub fn wire_name(name: &str) -> String {
    name.replace('.', "__")
}

pub fn convert(request: &ModelRequest, instructions: &str, label: Sensitivity) -> Request {
    let mut system = format!("{instructions}\n\n{}", request.system);
    for tool in &request.tools {
        let wire = wire_name(&tool.name);
        if wire != tool.name {
            system = system.replace(&tool.name, &wire);
        }
    }
    let mut messages = vec![Message::system(system)];
    for message in &request.messages {
        native(message, label, &mut messages);
    }
    let tools = request
        .tools
        .iter()
        .map(|tool| sysora_provider::ToolSpec {
            name: wire_name(&tool.name),
            description: tool.description.clone(),
            parameters: tool.input_schema.clone(),
        })
        .collect();
    Request {
        messages,
        tools,
        tool_choice: ToolChoice::Auto,
        response_format: ResponseFormat::Text,
        max_output_tokens: Some(request.max_output_tokens),
        temperature: Some(0.0),
        stop: Vec::new(),
    }
}

fn provider_role(role: Role) -> sysora_provider::Role {
    match role {
        Role::User => sysora_provider::Role::User,
        Role::Assistant => sysora_provider::Role::Assistant,
    }
}

fn native(message: &sysora_harness::Message, label: Sensitivity, out: &mut Vec<Message>) {
    let mut parts = Vec::new();
    for part in &message.parts {
        match part {
            Part::Text { text } => {
                parts.push(sysora_provider::Part::Text { text: text.clone(), label });
            }
            Part::ToolCall { id, tool, arguments } => {
                parts.push(sysora_provider::Part::ToolCall(sysora_provider::ToolCall {
                    id: id.clone(),
                    name: wire_name(tool),
                    arguments: arguments.clone(),
                    label,
                }));
            }
            Part::ToolResult { call, content, error, .. } => {
                out.push(Message::new(
                    sysora_provider::Role::Tool,
                    vec![sysora_provider::Part::ToolResult(sysora_provider::ToolResult {
                        call_id: call.clone(),
                        content: content.clone(),
                        is_error: *error,
                        label,
                    })],
                ));
            }
        }
    }
    if !parts.is_empty() {
        out.push(Message::new(provider_role(message.role), parts));
    }
}

impl LanguageModel for GatewayModel {
    fn complete(
        &self,
        request: &ModelRequest,
        cancel: &CancelToken,
    ) -> Result<ModelResponse, ModelError> {
        if cancel.is_cancelled() {
            return Err(ModelError::Cancelled);
        }
        let converted = self.convert(request);
        let names: BTreeMap<String, String> =
            request.tools.iter().map(|tool| (wire_name(&tool.name), tool.name.clone())).collect();
        match self.complete_with(&converted, cancel) {
            Ok(completion) => self.accept(&completion, &names),
            Err(error) => Err(self.fail(&error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use sysora_harness::{Message, ModelRequest, Part, Role, ToolSpec};
    use sysora_provider::{ResponseFormat, Sensitivity};

    use super::{FaultKind, convert, wire_name};

    fn request() -> ModelRequest {
        ModelRequest {
            system: "system text".to_owned(),
            messages: vec![
                Message { role: Role::User, parts: vec![Part::Text { text: "goal".to_owned() }] },
                Message {
                    role: Role::Assistant,
                    parts: vec![Part::ToolCall {
                        id: "c1-0".to_owned(),
                        tool: "code.read_file".to_owned(),
                        arguments: json!({"path": "src/lib.rs"}),
                    }],
                },
                Message {
                    role: Role::User,
                    parts: vec![Part::ToolResult {
                        call: "c1-0".to_owned(),
                        tool: "code.read_file".to_owned(),
                        content: "{\"text\":\"fn main() {}\"}".to_owned(),
                        error: false,
                        elided: false,
                    }],
                },
            ],
            tools: vec![ToolSpec {
                name: "code.read_file".to_owned(),
                description: "Reads a file.".to_owned(),
                input_schema: json!({"type": "object"}),
            }],
            max_output_tokens: 512,
        }
    }

    #[test]
    fn a_session_sends_structured_tool_parts_with_the_restricted_label() {
        let converted = convert(&request(), "role instructions", Sensitivity::Restricted);
        assert_eq!(converted.tools.len(), 1);
        assert_eq!(converted.response_format, ResponseFormat::Text);
        assert_eq!(converted.messages[0].parts[0].label(), Sensitivity::Aggregate);
        assert_eq!(converted.messages[1].parts[0].label(), Sensitivity::Restricted);
        assert_eq!(converted.messages.len(), 4);
        assert_eq!(converted.max_output_tokens, Some(512));
    }

    #[test]
    fn tool_names_reach_the_wire_without_dots_and_history_uses_the_same_names() {
        let converted = convert(&request(), "read with code.read_file", Sensitivity::Restricted);
        assert_eq!(converted.tools[0].name, "code__read_file");
        let sysora_provider::Part::Text { text, .. } = &converted.messages[0].parts[0] else {
            panic!("the first message should be the system text");
        };
        assert!(text.contains("read with code__read_file") && !text.contains("code.read_file"));
        assert_eq!(wire_name("finish"), "finish");
        assert_eq!(wire_name("patch.apply"), "patch__apply");
        let sysora_provider::Part::ToolCall(call) = &converted.messages[2].parts[0] else {
            panic!("the second message should hold the earlier call");
        };
        assert_eq!(call.name, "code__read_file");
        assert!(converted.tools.iter().all(|tool| {
            tool.name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
        }));
    }

    #[test]
    fn provider_errors_map_to_typed_faults() {
        use sysora_provider::ErrorKind;
        assert_eq!(FaultKind::of(ErrorKind::Unreachable), FaultKind::Unreachable);
        assert_eq!(FaultKind::of(ErrorKind::Filtered), FaultKind::Refused);
        assert_eq!(FaultKind::of(ErrorKind::EgressRefused), FaultKind::EgressRefused);
        assert_eq!(FaultKind::of(ErrorKind::Credential), FaultKind::Unauthorized);
        assert_eq!(FaultKind::of(ErrorKind::Busy), FaultKind::RateLimited);
    }
}
