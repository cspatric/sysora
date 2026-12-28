use serde::Deserialize;
use serde_json::{Map, Number, Value, json};
use sysora_provider::{
    ErrorKind, FinishReason, Message, Part, ProviderError, Request, Response, ResponseFormat, Role,
    Sensitivity, ToolCall, ToolChoice, Usage, snippet,
};
use sysora_provider_http::Response as HttpResponse;

const NAME_LIMIT: usize = 64;

pub fn invalid(message: impl Into<String>) -> ProviderError {
    ProviderError::new(ErrorKind::InvalidResponse, message)
}

fn short(name: &str) -> String {
    snippet(name.as_bytes(), NAME_LIMIT)
}

struct Turn {
    role: &'static str,
    blocks: Vec<Value>,
}

fn number(value: f32) -> Option<Value> {
    let parsed: f64 = value.to_string().parse().ok()?;
    Number::from_f64(parsed).map(Value::Number)
}

pub fn messages_body(request: &Request, model: &str, stream: bool) -> Result<Value, ProviderError> {
    if request.response_format != ResponseFormat::Text {
        return Err(ProviderError::new(
            ErrorKind::Unsupported,
            "the Messages API has no JSON mode, describe the format in the prompt instead",
        ));
    }
    let max_tokens = request.max_output_tokens.ok_or_else(|| {
        ProviderError::new(
            ErrorKind::BadRequest,
            "the Messages API needs a limit on output tokens and the request has none",
        )
    })?;
    let (system, turns) = split(request);
    let mut body = Map::new();
    body.insert("model".to_owned(), Value::from(model));
    body.insert("max_tokens".to_owned(), Value::from(max_tokens));
    if !system.is_empty() {
        body.insert("system".to_owned(), Value::from(system.join("\n\n")));
    }
    let messages =
        turns.into_iter().map(|turn| json!({"role": turn.role, "content": turn.blocks})).collect();
    body.insert("messages".to_owned(), Value::Array(messages));
    if !request.tools.is_empty() {
        let tools = request
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "name": tool.name,
                    "description": tool.description,
                    "input_schema": tool.parameters,
                })
            })
            .collect();
        body.insert("tools".to_owned(), Value::Array(tools));
        let choice = match request.tool_choice {
            ToolChoice::Auto => "auto",
            ToolChoice::None => "none",
            ToolChoice::Required => "any",
        };
        body.insert("tool_choice".to_owned(), json!({"type": choice}));
    }
    if let Some(temperature) = request.temperature.and_then(number) {
        body.insert("temperature".to_owned(), temperature);
    }
    if !request.stop.is_empty() {
        body.insert("stop_sequences".to_owned(), json!(request.stop));
    }
    if stream {
        body.insert("stream".to_owned(), Value::Bool(true));
    }
    Ok(Value::Object(body))
}

fn split(request: &Request) -> (Vec<String>, Vec<Turn>) {
    let mut system = Vec::new();
    let mut turns: Vec<Turn> = Vec::new();
    for message in &request.messages {
        if message.role == Role::System {
            let text: Vec<&str> = message
                .parts
                .iter()
                .filter_map(|part| match part {
                    Part::Text { text, .. } if !text.is_empty() => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            if !text.is_empty() {
                system.push(text.join("\n"));
            }
            continue;
        }
        let (role, blocks) = blocks(message);
        if blocks.is_empty() {
            continue;
        }
        match turns.last_mut() {
            Some(last) if last.role == role => last.blocks.extend(blocks),
            _ => turns.push(Turn { role, blocks }),
        }
    }
    (system, turns)
}

fn blocks(message: &Message) -> (&'static str, Vec<Value>) {
    let mut results = Vec::new();
    let mut text = Vec::new();
    let mut calls = Vec::new();
    for part in &message.parts {
        match part {
            Part::Text { text: value, .. } if !value.is_empty() => {
                text.push(json!({"type": "text", "text": value}));
            }
            Part::Text { .. } => {}
            Part::ToolCall(call) => calls.push(json!({
                "type": "tool_use",
                "id": call.id,
                "name": call.name,
                "input": call.arguments,
            })),
            Part::ToolResult(result) => results.push(json!({
                "type": "tool_result",
                "tool_use_id": result.call_id,
                "content": result.content,
                "is_error": result.is_error,
            })),
        }
    }
    if message.role == Role::Assistant {
        text.extend(calls);
        ("assistant", text)
    } else {
        results.extend(text);
        ("user", results)
    }
}

#[derive(Debug, Deserialize)]
struct WireMessage {
    #[serde(default)]
    model: Option<String>,
    content: Vec<WireBlock>,
    #[serde(default)]
    stop_reason: Option<String>,
    #[serde(default)]
    usage: Option<WireUsage>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WireBlock {
    Text {
        text: String,
    },
    ToolUse {
        id: String,
        name: String,
        #[serde(default)]
        input: Value,
    },
    #[serde(other)]
    Other,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub struct WireUsage {
    #[serde(default)]
    pub input_tokens: Option<u32>,
    #[serde(default)]
    pub output_tokens: Option<u32>,
}

impl From<WireUsage> for Usage {
    fn from(usage: WireUsage) -> Self {
        Self { input_tokens: usage.input_tokens, output_tokens: usage.output_tokens }
    }
}

pub fn finish_reason(reason: Option<&str>) -> FinishReason {
    match reason {
        Some("end_turn" | "stop_sequence") => FinishReason::Stop,
        Some("max_tokens") => FinishReason::Length,
        Some("tool_use") => FinishReason::ToolCalls,
        Some("refusal") => FinishReason::Filtered,
        _ => FinishReason::Other,
    }
}

pub fn input_object(input: Value, name: &str) -> Result<Value, ProviderError> {
    match input {
        Value::Null => Ok(Value::Object(Map::new())),
        object @ Value::Object(_) => Ok(object),
        _ => Err(invalid(format!("the input of tool call `{}` is not an object", short(name)))),
    }
}

pub fn completion(reply: &HttpResponse) -> Result<Response, ProviderError> {
    let wire: WireMessage = reply.json()?;
    let mut parts = Vec::new();
    let mut text = String::new();
    let mut calls = Vec::new();
    for block in wire.content {
        match block {
            WireBlock::Text { text: piece } => text.push_str(&piece),
            WireBlock::ToolUse { id, name, input } => {
                let arguments = input_object(input, &name)?;
                calls.push(Part::ToolCall(ToolCall {
                    id,
                    name,
                    arguments,
                    label: Sensitivity::Aggregate,
                }));
            }
            WireBlock::Other => {}
        }
    }
    if !text.is_empty() {
        parts.push(Part::Text { text, label: Sensitivity::Aggregate });
    }
    parts.extend(calls);
    Ok(Response {
        message: Message::new(Role::Assistant, parts),
        finish: finish_reason(wire.stop_reason.as_deref()),
        usage: wire.usage.map(Usage::from).unwrap_or_default(),
        model: wire.model,
    })
}

#[derive(Debug, Default, Deserialize)]
struct WireModel {
    #[serde(default)]
    max_input_tokens: Option<u32>,
    #[serde(default)]
    max_tokens: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    pub context_window: Option<u32>,
    pub max_output_tokens: Option<u32>,
}

pub fn model_limits(reply: &HttpResponse) -> Result<Limits, ProviderError> {
    let model: WireModel = reply.json()?;
    Ok(Limits { context_window: model.max_input_tokens, max_output_tokens: model.max_tokens })
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use sysora_provider::{
        ErrorKind, FinishReason, Message, Part, Request, ResponseFormat, Role, Sensitivity,
        ToolCall, ToolChoice, ToolResult, ToolSpec, Usage,
    };
    use sysora_provider_http::Response as HttpResponse;

    use super::{Limits, completion, finish_reason, messages_body, model_limits};

    fn reply(value: &Value) -> HttpResponse {
        HttpResponse {
            status: 200,
            content_type: Some("application/json".to_owned()),
            body: value.to_string().into_bytes(),
        }
    }

    fn request() -> Request {
        let mut request = Request::new(vec![
            Message::system("You observe hosts."),
            Message::user("How full is the disk?", Sensitivity::Aggregate),
        ]);
        request.max_output_tokens = Some(256);
        request
    }

    fn call() -> ToolCall {
        ToolCall {
            id: "toolu_01".to_owned(),
            name: "lookup_usage".to_owned(),
            arguments: json!({"path": "/var"}),
            label: Sensitivity::Aggregate,
        }
    }

    #[test]
    fn the_system_prompt_moves_out_of_the_messages_and_the_limit_is_sent() {
        let body = messages_body(&request(), "m", false).unwrap();
        assert_eq!(
            body,
            json!({
                "model": "m",
                "max_tokens": 256,
                "system": "You observe hosts.",
                "messages": [{"role": "user", "content": [{"type": "text", "text": "How full is the disk?"}]}]
            })
        );
    }

    #[test]
    fn a_request_without_a_limit_or_with_a_json_format_is_refused_and_nothing_is_invented() {
        let mut bare = request();
        bare.max_output_tokens = None;
        assert_eq!(messages_body(&bare, "m", false).unwrap_err().kind(), ErrorKind::BadRequest);
        let mut json_mode = request();
        json_mode.response_format = ResponseFormat::JsonObject;
        assert_eq!(
            messages_body(&json_mode, "m", false).unwrap_err().kind(),
            ErrorKind::Unsupported
        );
    }

    #[test]
    fn tools_choices_and_options_use_the_documented_names() {
        let mut request = request();
        request.tools.push(ToolSpec {
            name: "lookup_usage".to_owned(),
            description: "Return the disk usage of a path".to_owned(),
            parameters: json!({"type": "object"}),
        });
        request.temperature = Some(0.25);
        request.stop = vec!["END".to_owned()];
        for (choice, name) in
            [(ToolChoice::Auto, "auto"), (ToolChoice::None, "none"), (ToolChoice::Required, "any")]
        {
            request.tool_choice = choice;
            let body = messages_body(&request, "m", true).unwrap();
            assert_eq!(body["tool_choice"], json!({"type": name}));
            assert_eq!(body["tools"][0]["input_schema"], json!({"type": "object"}));
            assert_eq!(body["temperature"].to_string(), "0.25");
            assert_eq!(body["stop_sequences"], json!(["END"]));
            assert_eq!(body["stream"], true);
        }
    }

    #[test]
    fn tool_results_go_into_one_user_message_before_any_text() {
        let mut request = request();
        request.messages.push(Message::new(
            Role::Assistant,
            vec![
                Part::Text { text: "Let me check.".to_owned(), label: Sensitivity::Aggregate },
                Part::ToolCall(call()),
                Part::ToolCall(ToolCall { id: "toolu_02".to_owned(), ..call() }),
            ],
        ));
        request.messages.push(Message::tool_result("toolu_01", "91% used", Sensitivity::Aggregate));
        request.messages.push(Message::new(
            Role::Tool,
            vec![Part::ToolResult(ToolResult {
                call_id: "toolu_02".to_owned(),
                content: "boom".to_owned(),
                is_error: true,
                label: Sensitivity::Aggregate,
            })],
        ));
        request.messages.push(Message::user("and now?", Sensitivity::Aggregate));
        let body = messages_body(&request, "m", false).unwrap();
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[1]["role"], "assistant");
        assert_eq!(messages[1]["content"][0], json!({"type": "text", "text": "Let me check."}));
        assert_eq!(messages[1]["content"][1]["type"], "tool_use");
        assert_eq!(messages[1]["content"][1]["input"], json!({"path": "/var"}));
        let results = messages[2]["content"].as_array().unwrap();
        assert_eq!(results.len(), 3);
        assert_eq!(messages[2]["role"], "user");
        assert_eq!(results[0]["tool_use_id"], "toolu_01");
        assert_eq!(results[0]["is_error"], false);
        assert_eq!(results[1]["tool_use_id"], "toolu_02");
        assert_eq!(results[1]["is_error"], true);
        assert_eq!(results[2], json!({"type": "text", "text": "and now?"}));
    }

    #[test]
    fn inside_one_message_the_results_still_come_before_the_text() {
        let mut request = request();
        request.messages.push(Message::new(
            Role::User,
            vec![
                Part::Text { text: "and now?".to_owned(), label: Sensitivity::Aggregate },
                Part::ToolResult(ToolResult {
                    call_id: "toolu_01".to_owned(),
                    content: "91% used".to_owned(),
                    is_error: false,
                    label: Sensitivity::Aggregate,
                }),
            ],
        ));
        let body = messages_body(&request, "m", false).unwrap();
        let content = body["messages"][0]["content"].as_array().unwrap();
        assert_eq!(content.len(), 3);
        assert_eq!(content[1]["type"], "tool_result");
        assert_eq!(content[2]["text"], "and now?");
    }

    #[test]
    fn empty_text_is_dropped_because_the_api_refuses_it() {
        let mut request = request();
        request.messages.push(Message::assistant("", Sensitivity::Aggregate));
        let body = messages_body(&request, "m", false).unwrap();
        assert_eq!(body["messages"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn an_answer_is_read_with_its_usage_and_unknown_blocks_are_skipped() {
        let response = completion(&reply(&json!({
            "id": "msg_01",
            "type": "message",
            "role": "assistant",
            "model": "m-2025",
            "content": [
                {"type": "thinking", "thinking": "hmm", "signature": "abc"},
                {"type": "text", "text": "The disk "},
                {"type": "text", "text": "is 91% full."}
            ],
            "stop_reason": "end_turn",
            "stop_sequence": null,
            "usage": {"input_tokens": 11, "output_tokens": 7}
        })))
        .unwrap();
        assert_eq!(response.text(), "The disk is 91% full.");
        assert_eq!(response.finish, FinishReason::Stop);
        assert_eq!(response.usage, Usage { input_tokens: Some(11), output_tokens: Some(7) });
        assert_eq!(response.model.as_deref(), Some("m-2025"));
    }

    #[test]
    fn tool_use_blocks_become_tool_calls() {
        let response = completion(&reply(&json!({
            "content": [
                {"type": "text", "text": "Checking."},
                {"type": "tool_use", "id": "toolu_01", "name": "lookup_usage", "input": {"path": "/var"}},
                {"type": "tool_use", "id": "toolu_02", "name": "noop"}
            ],
            "stop_reason": "tool_use"
        })))
        .unwrap();
        let calls: Vec<_> = response.tool_calls().collect();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].id, "toolu_01");
        assert_eq!(calls[0].arguments, json!({"path": "/var"}));
        assert_eq!(calls[1].arguments, json!({}));
        assert_eq!(response.finish, FinishReason::ToolCalls);
    }

    #[test]
    fn broken_replies_are_invalid_and_never_echo_their_content() {
        let cases = [
            json!({"content": "sk-leak-0123456789"}),
            json!({"content": [{"type": "tool_use", "id": "x", "name": "n", "input": "sk-leak-0123456789"}]}),
            json!({"content": [{"type": "text"}]}),
            json!({"usage": {"input_tokens": -1}, "content": []}),
            json!({"type": "error", "error": {"type": "api_error", "message": "sk-leak-0123456789"}}),
            json!({"unexpected": true}),
        ];
        for case in cases {
            let error = completion(&reply(&case)).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidResponse, "{case}");
            assert!(!error.to_string().contains("0123456789"), "{error}");
        }
    }

    #[test]
    fn the_stop_reasons_map_to_the_neutral_ones() {
        assert_eq!(finish_reason(Some("end_turn")), FinishReason::Stop);
        assert_eq!(finish_reason(Some("stop_sequence")), FinishReason::Stop);
        assert_eq!(finish_reason(Some("max_tokens")), FinishReason::Length);
        assert_eq!(finish_reason(Some("tool_use")), FinishReason::ToolCalls);
        assert_eq!(finish_reason(Some("refusal")), FinishReason::Filtered);
        assert_eq!(finish_reason(Some("pause_turn")), FinishReason::Other);
        assert_eq!(finish_reason(None), FinishReason::Other);
    }

    #[test]
    fn the_model_record_may_report_its_limits() {
        let full = model_limits(&reply(&json!({
            "type": "model", "id": "m", "display_name": "M", "max_input_tokens": 200_000, "max_tokens": 64_000
        })))
        .unwrap();
        assert_eq!(full, Limits { context_window: Some(200_000), max_output_tokens: Some(64_000) });
        let bare = model_limits(&reply(&json!({"type": "model", "id": "m"}))).unwrap();
        assert_eq!(bare, Limits::default());
    }
}
