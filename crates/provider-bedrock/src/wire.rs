use serde::Deserialize;
use serde_json::{Map, Number, Value, json};
use sysora_provider::{
    ErrorKind, FinishReason, Message, Part, ProviderError, Request, Response, ResponseFormat, Role,
    Sensitivity, ToolCall, ToolChoice, Usage, snippet,
};
use sysora_provider_http::Response as HttpResponse;

const NAME_LIMIT: usize = 64;
pub const EMPTY_RESULT: &str = "(no output)";

fn invalid(message: impl Into<String>) -> ProviderError {
    ProviderError::new(ErrorKind::InvalidResponse, message)
}

fn number(value: f32) -> Option<Value> {
    let parsed: f64 = value.to_string().parse().ok()?;
    Number::from_f64(parsed).map(Value::Number)
}

struct Turn {
    role: &'static str,
    blocks: Vec<Value>,
}

pub fn health_body() -> Value {
    json!({"messages": []})
}

pub fn converse_body(request: &Request) -> Result<Value, ProviderError> {
    if request.response_format != ResponseFormat::Text {
        return Err(ProviderError::new(
            ErrorKind::Unsupported,
            "the Converse API has no JSON mode, describe the format in the prompt instead",
        ));
    }
    if !request.tools.is_empty() && request.tool_choice == ToolChoice::None {
        return Err(ProviderError::new(
            ErrorKind::Unsupported,
            "the Converse API cannot forbid tool use while tools are declared, leave the tools out instead",
        ));
    }
    let (system, turns) = split(request);
    let mut body = Map::new();
    let messages =
        turns.into_iter().map(|turn| json!({"role": turn.role, "content": turn.blocks})).collect();
    body.insert("messages".to_owned(), Value::Array(messages));
    if !system.is_empty() {
        let blocks = system.into_iter().map(|text| json!({"text": text})).collect();
        body.insert("system".to_owned(), Value::Array(blocks));
    }
    let mut inference = Map::new();
    if let Some(max_tokens) = request.max_output_tokens {
        inference.insert("maxTokens".to_owned(), Value::from(max_tokens));
    }
    if let Some(temperature) = request.temperature.and_then(number) {
        inference.insert("temperature".to_owned(), temperature);
    }
    if !request.stop.is_empty() {
        inference.insert("stopSequences".to_owned(), json!(request.stop));
    }
    if !inference.is_empty() {
        body.insert("inferenceConfig".to_owned(), Value::Object(inference));
    }
    if !request.tools.is_empty() {
        let tools: Vec<Value> = request
            .tools
            .iter()
            .map(|tool| {
                json!({"toolSpec": {
                    "name": tool.name,
                    "description": tool.description,
                    "inputSchema": {"json": tool.parameters},
                }})
            })
            .collect();
        let choice = match request.tool_choice {
            ToolChoice::Required => json!({"any": {}}),
            ToolChoice::Auto | ToolChoice::None => json!({"auto": {}}),
        };
        body.insert("toolConfig".to_owned(), json!({"tools": tools, "toolChoice": choice}));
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
                text.push(json!({"text": value}));
            }
            Part::Text { .. } => {}
            Part::ToolCall(call) => calls.push(json!({"toolUse": {
                "toolUseId": call.id,
                "name": call.name,
                "input": call.arguments,
            }})),
            Part::ToolResult(result) => {
                let content =
                    if result.content.is_empty() { EMPTY_RESULT } else { &result.content };
                let mut block = json!({
                    "toolUseId": result.call_id,
                    "content": [{"text": content}],
                });
                if result.is_error {
                    block["status"] = Value::from("error");
                }
                results.push(json!({"toolResult": block}));
            }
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
struct WireReply {
    output: WireOutput,
    #[serde(rename = "stopReason", default)]
    stop_reason: Option<String>,
    #[serde(default)]
    usage: Option<WireUsage>,
}

#[derive(Debug, Deserialize)]
struct WireOutput {
    message: WireMessage,
}

#[derive(Debug, Deserialize)]
struct WireMessage {
    content: Vec<WireBlock>,
}

#[derive(Debug, Deserialize)]
struct WireBlock {
    #[serde(default)]
    text: Option<String>,
    #[serde(rename = "toolUse", default)]
    tool_use: Option<WireToolUse>,
}

#[derive(Debug, Deserialize)]
struct WireToolUse {
    #[serde(rename = "toolUseId")]
    id: String,
    name: String,
    #[serde(default)]
    input: Value,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
struct WireUsage {
    #[serde(rename = "inputTokens", default)]
    input_tokens: Option<u32>,
    #[serde(rename = "outputTokens", default)]
    output_tokens: Option<u32>,
}

pub fn finish_reason(reason: Option<&str>) -> FinishReason {
    match reason {
        Some("end_turn" | "stop_sequence") => FinishReason::Stop,
        Some("max_tokens") => FinishReason::Length,
        Some("tool_use") => FinishReason::ToolCalls,
        Some("guardrail_intervened" | "content_filtered") => FinishReason::Filtered,
        _ => FinishReason::Other,
    }
}

fn input_object(input: Value, name: &str) -> Result<Value, ProviderError> {
    match input {
        Value::Null => Ok(Value::Object(Map::new())),
        object @ Value::Object(_) => Ok(object),
        _ => Err(invalid(format!(
            "the input of tool call `{}` is not an object",
            snippet(name.as_bytes(), NAME_LIMIT)
        ))),
    }
}

pub fn completion(reply: &HttpResponse) -> Result<Response, ProviderError> {
    let wire: WireReply = reply.json()?;
    let mut text = String::new();
    let mut calls = Vec::new();
    for block in wire.output.message.content {
        if let Some(piece) = block.text {
            text.push_str(&piece);
        }
        if let Some(call) = block.tool_use {
            let arguments = input_object(call.input, &call.name)?;
            calls.push(Part::ToolCall(ToolCall {
                id: call.id,
                name: call.name,
                arguments,
                label: Sensitivity::Aggregate,
            }));
        }
    }
    let mut parts = Vec::new();
    if !text.is_empty() {
        parts.push(Part::Text { text, label: Sensitivity::Aggregate });
    }
    parts.extend(calls);
    let usage = wire.usage.unwrap_or_default();
    Ok(Response {
        message: Message::new(Role::Assistant, parts),
        finish: finish_reason(wire.stop_reason.as_deref()),
        usage: Usage { input_tokens: usage.input_tokens, output_tokens: usage.output_tokens },
        model: None,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use sysora_provider::{
        ErrorKind, FinishReason, Message, Part, Request, ResponseFormat, Role, Sensitivity,
        ToolCall, ToolChoice, ToolResult, ToolSpec, Usage,
    };
    use sysora_provider_http::Response as HttpResponse;

    use super::{EMPTY_RESULT, completion, converse_body, finish_reason, health_body};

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

    fn spec() -> ToolSpec {
        ToolSpec {
            name: "lookup_usage".to_owned(),
            description: "Return the disk usage of a path".to_owned(),
            parameters: json!({"type": "object"}),
        }
    }

    fn call() -> ToolCall {
        ToolCall {
            id: "tooluse_01".to_owned(),
            name: "lookup_usage".to_owned(),
            arguments: json!({"path": "/var"}),
            label: Sensitivity::Aggregate,
        }
    }

    #[test]
    fn the_system_prompt_the_messages_and_the_limit_use_the_converse_names() {
        let body = converse_body(&request()).unwrap();
        assert_eq!(
            body,
            json!({
                "messages": [{"role": "user", "content": [{"text": "How full is the disk?"}]}],
                "system": [{"text": "You observe hosts."}],
                "inferenceConfig": {"maxTokens": 256}
            })
        );
    }

    #[test]
    fn without_any_option_there_is_no_inference_config() {
        let mut bare = request();
        bare.max_output_tokens = None;
        let body = converse_body(&bare).unwrap();
        assert!(body.get("inferenceConfig").is_none(), "{body}");
        let mut full = request();
        full.temperature = Some(0.25);
        full.stop = vec!["END".to_owned()];
        let body = converse_body(&full).unwrap();
        assert_eq!(
            body["inferenceConfig"],
            json!({"maxTokens": 256, "temperature": 0.25, "stopSequences": ["END"]})
        );
    }

    #[test]
    fn a_json_format_is_refused_because_the_api_has_none() {
        let mut json_mode = request();
        json_mode.response_format = ResponseFormat::JsonObject;
        assert_eq!(converse_body(&json_mode).unwrap_err().kind(), ErrorKind::Unsupported);
    }

    #[test]
    fn tools_use_the_tool_spec_shape_and_the_choice_names() {
        let mut with_tools = request();
        with_tools.tools.push(spec());
        let auto = converse_body(&with_tools).unwrap();
        assert_eq!(
            auto["toolConfig"],
            json!({
                "tools": [{"toolSpec": {
                    "name": "lookup_usage",
                    "description": "Return the disk usage of a path",
                    "inputSchema": {"json": {"type": "object"}}
                }}],
                "toolChoice": {"auto": {}}
            })
        );
        with_tools.tool_choice = ToolChoice::Required;
        let required = converse_body(&with_tools).unwrap();
        assert_eq!(required["toolConfig"]["toolChoice"], json!({"any": {}}));
    }

    #[test]
    fn forbidding_tools_while_declaring_them_is_refused_and_no_tools_means_no_config() {
        let mut forbidden = request();
        forbidden.tools.push(spec());
        forbidden.tool_choice = ToolChoice::None;
        assert_eq!(converse_body(&forbidden).unwrap_err().kind(), ErrorKind::Unsupported);
        let mut none = request();
        none.tool_choice = ToolChoice::None;
        assert!(converse_body(&none).unwrap().get("toolConfig").is_none());
    }

    #[test]
    fn a_tool_round_trip_puts_results_first_and_merges_turns_of_the_same_role() {
        let mut conversation = request();
        conversation.tools.push(spec());
        conversation.messages.push(Message::new(
            Role::Assistant,
            vec![
                Part::Text { text: "Checking.".to_owned(), label: Sensitivity::Aggregate },
                Part::ToolCall(call()),
            ],
        ));
        conversation.messages.push(Message::tool_result(
            "tooluse_01",
            "91% used",
            Sensitivity::Aggregate,
        ));
        conversation.messages.push(Message::user("Thanks.", Sensitivity::Aggregate));
        let body = converse_body(&conversation).unwrap();
        assert_eq!(
            body["messages"],
            json!([
                {"role": "user", "content": [{"text": "How full is the disk?"}]},
                {"role": "assistant", "content": [
                    {"text": "Checking."},
                    {"toolUse": {"toolUseId": "tooluse_01", "name": "lookup_usage", "input": {"path": "/var"}}}
                ]},
                {"role": "user", "content": [
                    {"toolResult": {"toolUseId": "tooluse_01", "content": [{"text": "91% used"}]}},
                    {"text": "Thanks."}
                ]}
            ])
        );
    }

    #[test]
    fn inside_one_message_the_results_still_come_before_the_text() {
        let mut conversation = request();
        conversation.messages.push(Message::new(Role::Assistant, vec![Part::ToolCall(call())]));
        conversation.messages.push(Message::new(
            Role::Tool,
            vec![
                Part::Text { text: "Context.".to_owned(), label: Sensitivity::Aggregate },
                Part::ToolResult(ToolResult {
                    call_id: "tooluse_01".to_owned(),
                    content: "91% used".to_owned(),
                    is_error: false,
                    label: Sensitivity::Aggregate,
                }),
            ],
        ));
        let body = converse_body(&conversation).unwrap();
        let last = body["messages"].as_array().unwrap().last().unwrap().clone();
        assert_eq!(
            last["content"],
            json!([
                {"toolResult": {"toolUseId": "tooluse_01", "content": [{"text": "91% used"}]}},
                {"text": "Context."}
            ])
        );
    }

    #[test]
    fn an_error_result_is_flagged_and_an_empty_one_is_marked_rather_than_left_blank() {
        let mut conversation = request();
        conversation.messages.push(Message::new(Role::Assistant, vec![Part::ToolCall(call())]));
        conversation.messages.push(Message::new(
            Role::Tool,
            vec![Part::ToolResult(ToolResult {
                call_id: "tooluse_01".to_owned(),
                content: String::new(),
                is_error: true,
                label: Sensitivity::Aggregate,
            })],
        ));
        let body = converse_body(&conversation).unwrap();
        let last = body["messages"].as_array().unwrap().last().unwrap().clone();
        assert_eq!(
            last,
            json!({"role": "user", "content": [{"toolResult": {
                "toolUseId": "tooluse_01",
                "content": [{"text": EMPTY_RESULT}],
                "status": "error"
            }}]})
        );
    }

    #[test]
    fn empty_text_is_dropped_and_a_message_without_blocks_disappears() {
        let mut conversation = request();
        conversation.messages.push(Message::new(
            Role::Assistant,
            vec![Part::Text { text: String::new(), label: Sensitivity::Aggregate }],
        ));
        conversation.messages.push(Message::system(""));
        let body = converse_body(&conversation).unwrap();
        assert_eq!(body["messages"].as_array().unwrap().len(), 1);
        assert_eq!(body["system"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn the_health_probe_is_a_body_the_service_refuses_to_run() {
        assert_eq!(health_body(), json!({"messages": []}));
    }

    #[test]
    fn a_text_reply_becomes_a_message_with_its_finish_reason_and_usage() {
        let done = completion(&reply(&json!({
            "output": {"message": {"role": "assistant", "content": [{"text": "The disk is "}, {"text": "91% full."}]}},
            "stopReason": "end_turn",
            "usage": {"inputTokens": 11, "outputTokens": 7, "totalTokens": 18},
            "metrics": {"latencyMs": 400}
        })))
        .unwrap();
        assert_eq!(done.text(), "The disk is 91% full.");
        assert_eq!(done.finish, FinishReason::Stop);
        assert_eq!(done.usage, Usage { input_tokens: Some(11), output_tokens: Some(7) });
        assert_eq!(done.model, None);
    }

    #[test]
    fn a_tool_use_reply_keeps_the_id_the_name_and_the_object_input() {
        let done = completion(&reply(&json!({
            "output": {"message": {"role": "assistant", "content": [
                {"text": "Checking."},
                {"toolUse": {"toolUseId": "tooluse_9", "name": "lookup_usage", "input": {"path": "/var"}}},
                {"reasoningContent": {"reasoningText": {"text": "ignored"}}}
            ]}},
            "stopReason": "tool_use"
        })))
        .unwrap();
        let calls: Vec<_> = done.tool_calls().collect();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].id, "tooluse_9");
        assert_eq!(calls[0].arguments, json!({"path": "/var"}));
        assert_eq!(done.finish, FinishReason::ToolCalls);
        assert_eq!(done.text(), "Checking.");
        assert_eq!(done.usage, Usage::default());
    }

    #[test]
    fn a_tool_input_that_is_not_an_object_is_invalid_and_does_not_echo_the_name_unbounded() {
        let long_name = "n".repeat(500);
        let error = completion(&reply(&json!({
            "output": {"message": {"role": "assistant", "content": [
                {"toolUse": {"toolUseId": "t", "name": long_name, "input": [1, 2]}}
            ]}}
        })))
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidResponse);
        assert!(error.message().len() < 200, "{}", error.message().len());
        let null_input = completion(&reply(&json!({
            "output": {"message": {"role": "assistant", "content": [
                {"toolUse": {"toolUseId": "t", "name": "n"}}
            ]}}
        })))
        .unwrap();
        assert_eq!(null_input.tool_calls().next().unwrap().arguments, json!({}));
    }

    #[test]
    fn a_reply_without_the_documented_output_is_invalid() {
        for value in [
            json!({"unexpected": true}),
            json!({"output": {}}),
            json!({"output": {"message": {}}}),
            json!({"output": {"message": {"content": "text"}}}),
            json!([]),
        ] {
            let error = completion(&reply(&value)).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidResponse, "{value}");
        }
    }

    #[test]
    fn stop_reasons_map_to_the_neutral_ones_and_unknown_ones_stay_other() {
        assert_eq!(finish_reason(Some("end_turn")), FinishReason::Stop);
        assert_eq!(finish_reason(Some("stop_sequence")), FinishReason::Stop);
        assert_eq!(finish_reason(Some("max_tokens")), FinishReason::Length);
        assert_eq!(finish_reason(Some("tool_use")), FinishReason::ToolCalls);
        assert_eq!(finish_reason(Some("guardrail_intervened")), FinishReason::Filtered);
        assert_eq!(finish_reason(Some("content_filtered")), FinishReason::Filtered);
        assert_eq!(finish_reason(Some("something_new")), FinishReason::Other);
        assert_eq!(finish_reason(None), FinishReason::Other);
    }
}
