use serde::Deserialize;
use serde_json::{Map, Number, Value, json};
use sysora_provider::{
    ErrorKind, FinishReason, Message, Part, ProviderError, Request, Response, ResponseFormat, Role,
    Sensitivity, ToolCall, ToolChoice, Usage, snippet,
};
use sysora_provider_http::Response as HttpResponse;

use crate::config::TokenField;

const NAME_LIMIT: usize = 64;

pub fn chat_body(request: &Request, model: &str, field: TokenField, stream: bool) -> Value {
    let mut body = Map::new();
    body.insert("model".to_owned(), Value::from(model));
    body.insert("messages".to_owned(), Value::Array(messages(request)));
    if !request.tools.is_empty() {
        let tools = request
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "type": "function",
                    "function": {
                        "name": tool.name,
                        "description": tool.description,
                        "parameters": tool.parameters,
                    }
                })
            })
            .collect();
        body.insert("tools".to_owned(), Value::Array(tools));
        let choice = match request.tool_choice {
            ToolChoice::Auto => "auto",
            ToolChoice::None => "none",
            ToolChoice::Required => "required",
        };
        body.insert("tool_choice".to_owned(), Value::from(choice));
    }
    match &request.response_format {
        ResponseFormat::Text => {}
        ResponseFormat::JsonObject => {
            body.insert("response_format".to_owned(), json!({"type": "json_object"}));
        }
        ResponseFormat::JsonSchema { name, schema } => {
            body.insert(
                "response_format".to_owned(),
                json!({
                    "type": "json_schema",
                    "json_schema": {"name": name, "schema": schema, "strict": true}
                }),
            );
        }
    }
    if let Some(limit) = request.max_output_tokens {
        body.insert(field.name().to_owned(), Value::from(limit));
    }
    if let Some(temperature) = request.temperature.and_then(number) {
        body.insert("temperature".to_owned(), temperature);
    }
    if !request.stop.is_empty() {
        body.insert("stop".to_owned(), json!(request.stop));
    }
    if stream {
        body.insert("stream".to_owned(), Value::Bool(true));
        body.insert("stream_options".to_owned(), json!({"include_usage": true}));
    }
    Value::Object(body)
}

fn number(value: f32) -> Option<Value> {
    let parsed: f64 = value.to_string().parse().ok()?;
    Number::from_f64(parsed).map(Value::Number)
}

fn messages(request: &Request) -> Vec<Value> {
    let mut out = Vec::new();
    for message in &request.messages {
        out.extend(entry(message));
    }
    out
}

fn entry(message: &Message) -> Vec<Value> {
    let mut text: Vec<&str> = Vec::new();
    let mut calls: Vec<&ToolCall> = Vec::new();
    let mut results = Vec::new();
    for part in &message.parts {
        match part {
            Part::Text { text: value, .. } => text.push(value),
            Part::ToolCall(call) => calls.push(call),
            Part::ToolResult(result) => results.push(result),
        }
    }
    let mut out = Vec::new();
    if !text.is_empty() || !calls.is_empty() || results.is_empty() {
        let role = match message.role {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::Tool => "tool",
        };
        let content = if text.is_empty() && !calls.is_empty() {
            Value::Null
        } else {
            Value::from(text.join("\n"))
        };
        let mut value = Map::new();
        value.insert("role".to_owned(), Value::from(role));
        value.insert("content".to_owned(), content);
        if !calls.is_empty() {
            let calls = calls
                .iter()
                .map(|call| {
                    json!({
                        "id": call.id,
                        "type": "function",
                        "function": {"name": call.name, "arguments": call.arguments.to_string()}
                    })
                })
                .collect();
            value.insert("tool_calls".to_owned(), Value::Array(calls));
        }
        out.push(Value::Object(value));
    }
    for result in results {
        out.push(json!({
            "role": "tool",
            "tool_call_id": result.call_id,
            "content": result.content,
        }));
    }
    out
}

#[derive(Debug, Deserialize)]
struct WireCompletion {
    #[serde(default)]
    model: Option<String>,
    choices: Vec<WireChoice>,
    #[serde(default)]
    usage: Option<WireUsage>,
}

#[derive(Debug, Deserialize)]
struct WireChoice {
    message: WireMessage,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WireMessage {
    #[serde(default)]
    content: Option<Value>,
    #[serde(default)]
    tool_calls: Option<Vec<WireToolCall>>,
}

#[derive(Debug, Deserialize)]
struct WireToolCall {
    #[serde(default)]
    id: Option<String>,
    function: WireFunction,
}

#[derive(Debug, Deserialize)]
struct WireFunction {
    name: String,
    #[serde(default)]
    arguments: Option<Value>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
pub struct WireUsage {
    #[serde(default)]
    pub prompt_tokens: Option<u32>,
    #[serde(default)]
    pub completion_tokens: Option<u32>,
}

impl From<WireUsage> for Usage {
    fn from(usage: WireUsage) -> Self {
        Self { input_tokens: usage.prompt_tokens, output_tokens: usage.completion_tokens }
    }
}

pub fn invalid(message: impl Into<String>) -> ProviderError {
    ProviderError::new(ErrorKind::InvalidResponse, message)
}

fn short(name: &str) -> String {
    snippet(name.as_bytes(), NAME_LIMIT)
}

pub fn finish_reason(reason: Option<&str>, has_calls: bool) -> FinishReason {
    match reason {
        Some("stop") | None if has_calls => FinishReason::ToolCalls,
        Some("stop") => FinishReason::Stop,
        Some("length") => FinishReason::Length,
        Some("tool_calls" | "function_call") => FinishReason::ToolCalls,
        Some("content_filter") => FinishReason::Filtered,
        _ => FinishReason::Other,
    }
}

fn content_text(content: Option<Value>) -> String {
    match content {
        Some(Value::String(text)) => text,
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .concat(),
        _ => String::new(),
    }
}

pub fn arguments(value: Option<Value>, name: &str) -> Result<Value, ProviderError> {
    match value {
        None | Some(Value::Null) => Ok(Value::Object(Map::new())),
        Some(Value::String(text)) if text.trim().is_empty() => Ok(Value::Object(Map::new())),
        Some(Value::String(text)) => serde_json::from_str(&text).map_err(|_| {
            invalid(format!("the arguments of tool call `{}` are not valid JSON", short(name)))
        }),
        Some(object @ Value::Object(_)) => Ok(object),
        Some(_) => Err(invalid(format!(
            "the arguments of tool call `{}` are neither text nor an object",
            short(name)
        ))),
    }
}

pub fn completion(reply: &HttpResponse) -> Result<Response, ProviderError> {
    let wire: WireCompletion = reply.json()?;
    let choice =
        wire.choices.into_iter().next().ok_or_else(|| invalid("the reply has no choices"))?;
    let mut parts = Vec::new();
    let text = content_text(choice.message.content);
    if !text.is_empty() {
        parts.push(Part::Text { text, label: Sensitivity::Aggregate });
    }
    let mut calls = 0_usize;
    for (index, call) in choice.message.tool_calls.unwrap_or_default().into_iter().enumerate() {
        let arguments = arguments(call.function.arguments, &call.function.name)?;
        let id = call.id.filter(|id| !id.is_empty()).unwrap_or_else(|| format!("call_{index}"));
        parts.push(Part::ToolCall(ToolCall {
            id,
            name: call.function.name,
            arguments,
            label: Sensitivity::Aggregate,
        }));
        calls += 1;
    }
    Ok(Response {
        message: Message::new(Role::Assistant, parts),
        finish: finish_reason(choice.finish_reason.as_deref(), calls > 0),
        usage: wire.usage.map(Usage::from).unwrap_or_default(),
        model: wire.model,
    })
}

#[derive(Debug, Deserialize)]
struct WireModels {
    data: Vec<WireModel>,
}

#[derive(Debug, Deserialize)]
pub struct WireModel {
    pub id: String,
    #[serde(default)]
    pub max_model_len: Option<u32>,
}

pub fn models(reply: &HttpResponse) -> Result<Vec<WireModel>, ProviderError> {
    Ok(reply.json::<WireModels>()?.data)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use sysora_provider::{
        ErrorKind, FinishReason, Message, Part, Request, ResponseFormat, Sensitivity, ToolCall,
        ToolChoice, ToolSpec, Usage,
    };
    use sysora_provider_http::Response as HttpResponse;

    use super::{chat_body, completion, finish_reason, models};
    use crate::config::TokenField;

    fn reply(value: &Value) -> HttpResponse {
        HttpResponse {
            status: 200,
            content_type: Some("application/json".to_owned()),
            body: value.to_string().into_bytes(),
        }
    }

    fn tool() -> ToolSpec {
        ToolSpec {
            name: "lookup_usage".to_owned(),
            description: "Return the disk usage of a path".to_owned(),
            parameters: json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        }
    }

    #[test]
    fn a_plain_request_has_only_what_it_needs() {
        let request = Request::new(vec![
            Message::system("You observe hosts."),
            Message::user("How full is the disk?", Sensitivity::Aggregate),
        ]);
        let body = chat_body(&request, "m", TokenField::MaxTokens, false);
        assert_eq!(
            body,
            json!({
                "model": "m",
                "messages": [
                    {"role": "system", "content": "You observe hosts."},
                    {"role": "user", "content": "How full is the disk?"}
                ]
            })
        );
    }

    #[test]
    fn options_tools_and_formats_are_mapped_to_the_documented_fields() {
        let mut request = Request::new(vec![Message::user("hi", Sensitivity::Aggregate)]);
        request.tools.push(tool());
        request.tool_choice = ToolChoice::Required;
        request.response_format = ResponseFormat::JsonSchema {
            name: "usage".to_owned(),
            schema: json!({"type": "object"}),
        };
        request.max_output_tokens = Some(256);
        request.temperature = Some(0.2);
        request.stop = vec!["END".to_owned()];
        let body = chat_body(&request, "m", TokenField::MaxCompletionTokens, true);
        assert_eq!(body["tool_choice"], "required");
        assert_eq!(body["tools"][0]["type"], "function");
        assert_eq!(body["tools"][0]["function"]["name"], "lookup_usage");
        assert_eq!(body["response_format"]["json_schema"]["name"], "usage");
        assert_eq!(body["max_completion_tokens"], 256);
        assert!(body.get("max_tokens").is_none());
        assert_eq!(body["temperature"].to_string(), "0.2");
        assert_eq!(body["stop"], json!(["END"]));
        assert_eq!(body["stream"], true);
        assert_eq!(body["stream_options"], json!({"include_usage": true}));
        request.response_format = ResponseFormat::JsonObject;
        request.tools.clear();
        let body = chat_body(&request, "m", TokenField::MaxTokens, false);
        assert_eq!(body["response_format"], json!({"type": "json_object"}));
        assert!(body.get("tools").is_none() && body.get("tool_choice").is_none());
        assert_eq!(body["max_tokens"], 256);
    }

    #[test]
    fn a_tool_call_and_its_result_become_the_assistant_and_tool_messages() {
        let mut request = Request::new(vec![Message::user("disk?", Sensitivity::Aggregate)]);
        let call = ToolCall {
            id: "call_1".to_owned(),
            name: "lookup_usage".to_owned(),
            arguments: json!({"path": "/var"}),
            label: Sensitivity::Aggregate,
        };
        request
            .messages
            .push(Message::new(sysora_provider::Role::Assistant, vec![Part::ToolCall(call)]));
        request.messages.push(Message::tool_result("call_1", "91% used", Sensitivity::Aggregate));
        let body = chat_body(&request, "m", TokenField::MaxTokens, false);
        assert_eq!(
            body["messages"][1],
            json!({
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": {"name": "lookup_usage", "arguments": "{\"path\":\"/var\"}"}
                }]
            })
        );
        assert_eq!(
            body["messages"][2],
            json!({"role": "tool", "tool_call_id": "call_1", "content": "91% used"})
        );
    }

    #[test]
    fn a_text_answer_is_read_with_its_usage_and_model() {
        let response = completion(&reply(&json!({
            "model": "m-2024",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "The disk is 91% full."},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 11, "completion_tokens": 7, "total_tokens": 18}
        })))
        .unwrap();
        assert_eq!(response.text(), "The disk is 91% full.");
        assert_eq!(response.finish, FinishReason::Stop);
        assert_eq!(response.usage, Usage { input_tokens: Some(11), output_tokens: Some(7) });
        assert_eq!(response.model.as_deref(), Some("m-2024"));
    }

    #[test]
    fn tool_calls_are_read_whether_the_arguments_are_text_or_an_object() {
        let response = completion(&reply(&json!({
            "choices": [{
                "message": {"role": "assistant", "content": null, "tool_calls": [
                    {"id": "call_1", "type": "function",
                     "function": {"name": "lookup_usage", "arguments": "{\"path\":\"/var\"}"}},
                    {"type": "function", "function": {"name": "other", "arguments": {"a": 1}}},
                    {"id": "", "type": "function", "function": {"name": "none"}}
                ]},
                "finish_reason": "stop"
            }]
        })))
        .unwrap();
        let calls: Vec<_> = response.tool_calls().collect();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0].arguments, json!({"path": "/var"}));
        assert_eq!(calls[1].id, "call_1");
        assert_eq!(calls[1].arguments, json!({"a": 1}));
        assert_eq!(calls[2].id, "call_2");
        assert_eq!(calls[2].arguments, json!({}));
        assert_eq!(response.finish, FinishReason::ToolCalls);
        assert_eq!(response.usage, Usage::default());
    }

    #[test]
    fn content_given_as_parts_is_joined() {
        let response = completion(&reply(&json!({
            "choices": [{"message": {"content": [
                {"type": "text", "text": "The disk "}, {"type": "text", "text": "is full."}
            ]}, "finish_reason": "length"}]
        })))
        .unwrap();
        assert_eq!(response.text(), "The disk is full.");
        assert_eq!(response.finish, FinishReason::Length);
    }

    #[test]
    fn broken_replies_are_invalid_and_never_echo_their_content() {
        let cases = [
            json!({"choices": []}),
            json!({"unexpected": "sk-leak-0123456789"}),
            json!({"choices": [{"message": {"tool_calls": [{"function": {"name": "x", "arguments": "{broken"}}]}}]}),
            json!({"choices": [{"message": {"tool_calls": [{"function": {"name": "x", "arguments": 7}}]}}]}),
            json!({"choices": [{"message": {"content": "x"}}], "usage": {"prompt_tokens": -1}}),
        ];
        for case in cases {
            let error = completion(&reply(&case)).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidResponse, "{case}");
            assert!(!error.to_string().contains("0123456789"), "{error}");
        }
    }

    #[test]
    fn the_finish_reasons_map_to_the_neutral_ones() {
        assert_eq!(finish_reason(Some("stop"), false), FinishReason::Stop);
        assert_eq!(finish_reason(Some("stop"), true), FinishReason::ToolCalls);
        assert_eq!(finish_reason(Some("length"), false), FinishReason::Length);
        assert_eq!(finish_reason(Some("tool_calls"), true), FinishReason::ToolCalls);
        assert_eq!(finish_reason(Some("function_call"), false), FinishReason::ToolCalls);
        assert_eq!(finish_reason(Some("content_filter"), false), FinishReason::Filtered);
        assert_eq!(finish_reason(Some("surprise"), false), FinishReason::Other);
        assert_eq!(finish_reason(None, false), FinishReason::Other);
        assert_eq!(finish_reason(None, true), FinishReason::ToolCalls);
    }

    #[test]
    fn the_model_list_reads_the_ids_and_the_context_length_of_vllm() {
        let list = models(&reply(&json!({
            "object": "list",
            "data": [{"id": "a", "object": "model"}, {"id": "b", "max_model_len": 8192}]
        })))
        .unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].max_model_len, None);
        assert_eq!(list[1].max_model_len, Some(8192));
        assert!(models(&reply(&json!({"data": "nope"}))).is_err());
    }
}
