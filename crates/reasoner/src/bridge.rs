use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};
use sysora_harness::{
    LanguageModel, ModelCall, ModelError, ModelRequest, ModelResponse, Part, Role, Stop, ToolSpec,
    Usage, WireNames, wire_tool_name,
};
use sysora_provider::{
    Cancel, Completion, ErrorKind, FinishReason, Gateway, Message, ProviderError, Request,
    ResponseFormat, Sensitivity, ToolChoice,
};
use sysora_tool::CancelToken;

use crate::evidence::clean;

pub const MAX_REPLY_BYTES: usize = 16 * 1024;
pub const MAX_RESULT_BYTES: usize = 8 * 1024;
pub const CANCEL_POLL: Duration = Duration::from_millis(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Tools,
    JsonConstrained,
    JsonPrompted,
}

impl Mode {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Tools => "tools",
            Self::JsonConstrained => "json_constrained",
            Self::JsonPrompted => "json_prompted",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TargetFacts {
    pub provider: String,
    pub model: String,
    pub reachable: bool,
    pub tool_calling: Option<bool>,
    pub structured_output: Option<bool>,
    pub context_window: Option<u32>,
    pub max_output_tokens: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Discovery {
    pub mode: Mode,
    pub targets: Vec<TargetFacts>,
}

impl Discovery {
    pub fn max_output_tokens(&self) -> Option<u32> {
        self.targets.iter().filter_map(|target| target.max_output_tokens).min()
    }

    pub fn context_window(&self) -> Option<u32> {
        self.targets.iter().filter_map(|target| target.context_window).min()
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
    pub protocol_violations: u32,
    pub truncated_replies: u32,
    pub served_by: Option<(String, String)>,
    pub last_fault: Option<Fault>,
}

pub type SharedStats = Arc<Mutex<ModelStats>>;

fn lock(stats: &SharedStats) -> std::sync::MutexGuard<'_, ModelStats> {
    stats.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn discover(
    gateway: &Gateway,
    role: &str,
    cancel: &Cancel,
) -> Result<Discovery, ProviderError> {
    let plan = gateway.plan(role).ok_or_else(|| {
        ProviderError::new(
            ErrorKind::Misconfigured,
            format!("no provider is configured for the role {role}"),
        )
    })?;
    let mut targets = Vec::new();
    for target in plan.targets() {
        let probe = gateway.probe(&target.provider, cancel)?;
        targets.push(TargetFacts {
            provider: probe.provider.clone(),
            model: probe.model.clone(),
            reachable: probe.health.is_ok(),
            tool_calling: probe.capabilities.tool_calling.value(),
            structured_output: probe.capabilities.structured_output.value(),
            context_window: probe.capabilities.context_window.value(),
            max_output_tokens: probe.capabilities.max_output_tokens.value(),
        });
    }
    let all = |pick: fn(&TargetFacts) -> Option<bool>| {
        !targets.is_empty() && targets.iter().all(|target| pick(target) == Some(true))
    };
    let mode = if all(|target| target.tool_calling) {
        Mode::Tools
    } else if all(|target| target.structured_output) {
        Mode::JsonConstrained
    } else {
        Mode::JsonPrompted
    };
    Ok(Discovery { mode, targets })
}

#[derive(Debug)]
pub struct GatewayModel {
    gateway: Arc<Gateway>,
    role: String,
    instructions: String,
    label: Sensitivity,
    mode: Mode,
    stats: SharedStats,
}

impl GatewayModel {
    pub fn new(
        gateway: Arc<Gateway>,
        role: &str,
        instructions: &str,
        label: Sensitivity,
        mode: Mode,
        stats: SharedStats,
    ) -> Self {
        Self {
            gateway,
            role: role.to_owned(),
            instructions: instructions.to_owned(),
            label,
            mode,
            stats,
        }
    }

    pub const fn mode(&self) -> Mode {
        self.mode
    }

    pub fn convert(&self, request: &ModelRequest) -> Request {
        convert(request, &self.instructions, self.label, self.mode)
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
        {
            let mut stats = lock(&self.stats);
            stats.calls += 1;
            if kind == FaultKind::Refused {
                stats.refusals += 1;
            }
            stats.last_fault = Some(Fault { kind, message: clean(error.message(), 200) });
        }
        let message = clean(error.message(), 200);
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
        request: &ModelRequest,
    ) -> Result<ModelResponse, ModelError> {
        let response = &completion.response;
        let (mut input, output) = (
            u64::from(response.usage.input_tokens.unwrap_or_default()),
            u64::from(response.usage.output_tokens.unwrap_or_default()),
        );
        if input == 0 && output == 0 {
            input = completion.tokens_charged;
        }
        {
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
        }
        let usage = Usage { input_tokens: input, output_tokens: output };
        if response.finish == FinishReason::Filtered {
            lock(&self.stats).last_fault = Some(Fault {
                kind: FaultKind::Refused,
                message: "the answer was withheld by a content filter".to_owned(),
            });
            return Err(ModelError::ContentFiltered);
        }
        let mut text = response.text();
        if text.len() > MAX_REPLY_BYTES {
            let mut end = MAX_REPLY_BYTES;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
            lock(&self.stats).truncated_replies += 1;
        }
        let names = WireNames::new(&request.tools);
        let calls: Vec<ModelCall> = match self.mode {
            Mode::Tools => response
                .tool_calls()
                .enumerate()
                .map(|(index, call)| ModelCall {
                    id: format!("c{}-{index}", lock(&self.stats).calls),
                    tool: names.decode(&call.name),
                    arguments: call.arguments.clone(),
                })
                .collect(),
            Mode::JsonConstrained | Mode::JsonPrompted => {
                if let Some((tool, arguments)) = parse_action(&text, &request.tools) {
                    text.clear();
                    vec![ModelCall {
                        id: format!("c{}-0", lock(&self.stats).calls),
                        tool,
                        arguments,
                    }]
                } else {
                    if !text.trim_start().starts_with('{') {
                        lock(&self.stats).protocol_violations += 1;
                    }
                    Vec::new()
                }
            }
        };
        let stop = if !calls.is_empty() {
            Stop::ToolUse
        } else if response.finish == FinishReason::Length {
            Stop::MaxTokens
        } else {
            Stop::EndTurn
        };
        Ok(ModelResponse { text, calls, usage, stop })
    }
}

fn system_text(request: &ModelRequest, instructions: &str, mode: Mode) -> String {
    let mut text = format!("{instructions}\n\n{}", request.system);
    if mode == Mode::Tools {
        return WireNames::new(&request.tools).rewrite(&text);
    }
    text.push_str("\n\n");
    text.push_str(&protocol(&request.tools));
    text
}

pub fn convert(
    request: &ModelRequest,
    instructions: &str,
    label: Sensitivity,
    mode: Mode,
) -> Request {
    let mut messages = vec![Message::system(system_text(request, instructions, mode))];
    for message in &request.messages {
        match mode {
            Mode::Tools => native(message, label, &mut messages),
            Mode::JsonConstrained | Mode::JsonPrompted => rendered(message, label, &mut messages),
        }
    }
    let tools = if mode == Mode::Tools {
        request
            .tools
            .iter()
            .map(|tool| sysora_provider::ToolSpec {
                name: wire_tool_name(&tool.name),
                description: tool.description.clone(),
                parameters: tool.input_schema.clone(),
            })
            .collect()
    } else {
        Vec::new()
    };
    Request {
        messages,
        tools,
        tool_choice: ToolChoice::Auto,
        response_format: if mode == Mode::JsonConstrained {
            ResponseFormat::JsonObject
        } else {
            ResponseFormat::Text
        },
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
                    name: wire_tool_name(tool),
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

fn rendered(message: &sysora_harness::Message, label: Sensitivity, out: &mut Vec<Message>) {
    let mut text = String::new();
    for part in &message.parts {
        if !text.is_empty() {
            text.push('\n');
        }
        match part {
            Part::Text { text: body } => text.push_str(body),
            Part::ToolCall { tool, arguments, .. } => {
                text.push_str(&json!({ "tool": tool, "arguments": arguments }).to_string());
            }
            Part::ToolResult { call, tool, content, error, .. } => {
                let outcome = if *error { "failed" } else { "returned" };
                let _ = write!(
                    text,
                    "{tool} {outcome} for call {call}: {}",
                    clean_prefix(content, MAX_RESULT_BYTES)
                );
            }
        }
    }
    if !text.is_empty() {
        out.push(Message::new(
            provider_role(message.role),
            vec![sysora_provider::Part::Text { text, label }],
        ));
    }
}

fn clean_prefix(text: &str, max: usize) -> String {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

pub fn protocol(tools: &[ToolSpec]) -> String {
    let mut text = String::from(
        "You cannot call tools directly in this session. To use a tool, reply with exactly one JSON object and nothing else: {\"tool\": \"<name>\", \"arguments\": {...}}. The result arrives in the next message. The tools are:\n",
    );
    for tool in tools {
        let _ = writeln!(
            text,
            "- {}: {} Arguments schema: {}",
            tool.name, tool.description, tool.input_schema
        );
    }
    text.push_str("To end the session call the tool finish.");
    text
}

pub fn parse_action(text: &str, tools: &[ToolSpec]) -> Option<(String, Value)> {
    let trimmed = text.trim();
    let body = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .and_then(|rest| rest.trim().strip_suffix("```"))
        .map_or(trimmed, str::trim);
    let value: Value = serde_json::from_str(body).ok()?;
    let object = value.as_object()?;
    if object.keys().any(|key| key != "tool" && key != "arguments") {
        return None;
    }
    let tool = object.get("tool")?.as_str()?;
    if !tools.iter().any(|spec| spec.name == tool) {
        return None;
    }
    let arguments = object.get("arguments").cloned().unwrap_or_else(|| json!({}));
    arguments.is_object().then(|| (tool.to_owned(), arguments))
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
        if self.mode == Mode::Tools {
            let names = WireNames::new(&request.tools);
            if let Some(wire) = names.ambiguity() {
                return Err(ModelError::Unavailable(format!(
                    "two tools share the wire name {wire}"
                )));
            }
        }
        let converted = self.convert(request);
        match self.complete_with(&converted, cancel) {
            Ok(completion) => self.accept(&completion, request),
            Err(error) => Err(self.fail(&error)),
        }
    }
}

pub fn new_stats() -> SharedStats {
    Arc::new(Mutex::new(ModelStats::default()))
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use sysora_harness::{Message, ModelRequest, Part, Role, ToolSpec, is_wire_safe};
    use sysora_provider::{ResponseFormat, Sensitivity};

    use super::{FaultKind, Mode, parse_action, protocol};

    fn specs() -> Vec<ToolSpec> {
        vec![
            ToolSpec {
                name: "probe.run".to_owned(),
                description: "Runs a probe.".to_owned(),
                input_schema: json!({"type": "object"}),
            },
            ToolSpec {
                name: "finish".to_owned(),
                description: "Ends the session.".to_owned(),
                input_schema: json!({"type": "object"}),
            },
        ]
    }

    fn request() -> ModelRequest {
        ModelRequest {
            system: "system text".to_owned(),
            messages: vec![
                Message { role: Role::User, parts: vec![Part::Text { text: "goal".to_owned() }] },
                Message {
                    role: Role::Assistant,
                    parts: vec![Part::ToolCall {
                        id: "c1-0".to_owned(),
                        tool: "probe.run".to_owned(),
                        arguments: json!({"probe": "host_memory"}),
                    }],
                },
                Message {
                    role: Role::User,
                    parts: vec![Part::ToolResult {
                        call: "c1-0".to_owned(),
                        tool: "probe.run".to_owned(),
                        content: "{\"result\":{}}".to_owned(),
                        error: false,
                        elided: false,
                    }],
                },
            ],
            tools: specs(),
            max_output_tokens: 512,
        }
    }

    fn convert(mode: Mode) -> sysora_provider::Request {
        super::convert(&request(), "role instructions", Sensitivity::Identifying, mode)
    }

    #[test]
    fn a_tool_calling_session_sends_structured_tool_parts_with_the_data_label() {
        let converted = convert(Mode::Tools);
        assert_eq!(converted.tools.len(), 2);
        assert!(converted.tools.iter().all(|tool| is_wire_safe(&tool.name)));
        assert_eq!(converted.tools[0].name, "probe__run");
        assert_eq!(converted.response_format, ResponseFormat::Text);
        assert_eq!(converted.messages[0].parts[0].label(), Sensitivity::Aggregate);
        let data = &converted.messages[1].parts[0];
        assert_eq!(data.label(), Sensitivity::Identifying);
        assert_eq!(converted.messages.len(), 4);
        assert_eq!(converted.max_output_tokens, Some(512));
    }

    #[test]
    fn a_tool_calling_session_names_tools_the_way_hosted_providers_accept_them() {
        let converted = super::convert(
            &request(),
            "call probe.run, then finish",
            Sensitivity::Identifying,
            Mode::Tools,
        );
        let sysora_provider::Part::Text { text, .. } = &converted.messages[0].parts[0] else {
            panic!("the first message should be the system text");
        };
        assert!(text.contains("call probe__run, then finish"));
        assert!(!text.contains("probe.run"));
        let sysora_provider::Part::ToolCall(call) = &converted.messages[2].parts[0] else {
            panic!("the second message should hold the earlier call");
        };
        assert_eq!(call.name, "probe__run");
    }

    #[test]
    fn a_session_without_tool_calling_is_rendered_as_text_with_a_json_protocol() {
        let converted = convert(Mode::JsonConstrained);
        assert_eq!(converted.tools, Vec::new());
        assert_eq!(converted.response_format, ResponseFormat::JsonObject);
        let system = match &converted.messages[0].parts[0] {
            sysora_provider::Part::Text { text, .. } => text.clone(),
            other => panic!("{other:?}"),
        };
        assert!(system.contains("role instructions"));
        assert!(system.contains("probe.run"));
        assert_eq!(converted.messages.len(), 4);
        let prompted = convert(Mode::JsonPrompted);
        assert_eq!(prompted.response_format, ResponseFormat::Text);
    }

    #[test]
    fn only_a_well_formed_action_for_an_offered_tool_becomes_a_call() {
        let tools = specs();
        let call =
            parse_action(r#"{"tool":"probe.run","arguments":{"probe":"host_memory"}}"#, &tools);
        assert_eq!(call.unwrap().0, "probe.run");
        let fenced = parse_action(
            "```json\n{\"tool\":\"finish\",\"arguments\":{\"answer\":\"x\"}}\n```",
            &tools,
        );
        assert_eq!(fenced.unwrap().0, "finish");
        assert!(parse_action(r#"{"tool":"shell.run","arguments":{}}"#, &tools).is_none());
        assert!(parse_action(r#"{"tool":"probe.run","arguments":{},"extra":1}"#, &tools).is_none());
        assert!(parse_action(r#"{"tool":"probe.run","arguments":[1]}"#, &tools).is_none());
        assert!(parse_action("please run the probe", &tools).is_none());
        assert!(parse_action(r#"{"schema":1,"summary":"x"}"#, &tools).is_none());
        assert!(protocol(&tools).contains("finish"));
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
