use std::collections::HashMap;

use serde::Deserialize;
use serde_json::{Map, Number, Value, json};
use sysora_provider::{
    ErrorKind, FinishReason, Message, Part, ProviderError, Request, Response, ResponseFormat, Role,
    Sensitivity, ToolCall, ToolChoice, Usage, snippet,
};
use sysora_provider_http::Response as HttpResponse;

use crate::ids::IdSource;

const NAME_LIMIT: usize = 64;

pub fn invalid(message: impl Into<String>) -> ProviderError {
    ProviderError::new(ErrorKind::InvalidResponse, message)
}

fn short(name: &str) -> String {
    snippet(name.as_bytes(), NAME_LIMIT)
}

pub fn chat_body(
    request: &Request,
    model: &str,
    num_ctx: Option<u32>,
    stream: bool,
) -> Result<Value, ProviderError> {
    let mut body = Map::new();
    body.insert("model".to_owned(), Value::from(model));
    body.insert("messages".to_owned(), Value::Array(messages(request)));
    body.insert("stream".to_owned(), Value::Bool(stream));
    if !request.tools.is_empty() {
        match request.tool_choice {
            ToolChoice::Auto => {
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
            }
            ToolChoice::None => {}
            ToolChoice::Required => {
                return Err(ProviderError::new(
                    ErrorKind::Unsupported,
                    "the Ollama API has no way to force a tool call",
                ));
            }
        }
    }
    match &request.response_format {
        ResponseFormat::Text => {}
        ResponseFormat::JsonObject => {
            body.insert("format".to_owned(), Value::from("json"));
        }
        ResponseFormat::JsonSchema { schema, .. } => {
            body.insert("format".to_owned(), schema.clone());
        }
    }
    let mut options = Map::new();
    if let Some(limit) = request.max_output_tokens {
        options.insert("num_predict".to_owned(), Value::from(limit));
    }
    if let Some(temperature) = request.temperature.and_then(number) {
        options.insert("temperature".to_owned(), temperature);
    }
    if !request.stop.is_empty() {
        options.insert("stop".to_owned(), json!(request.stop));
    }
    if let Some(window) = num_ctx {
        options.insert("num_ctx".to_owned(), Value::from(window));
    }
    if !options.is_empty() {
        body.insert("options".to_owned(), Value::Object(options));
    }
    Ok(Value::Object(body))
}

fn number(value: f32) -> Option<Value> {
    let parsed: f64 = value.to_string().parse().ok()?;
    Number::from_f64(parsed).map(Value::Number)
}

fn messages(request: &Request) -> Vec<Value> {
    let mut names: HashMap<&str, &str> = HashMap::new();
    for (_, _, part) in request.parts() {
        if let Part::ToolCall(call) = part {
            names.insert(&call.id, &call.name);
        }
    }
    let mut out = Vec::new();
    for message in &request.messages {
        out.extend(entry(message, &names));
    }
    out
}

fn entry(message: &Message, names: &HashMap<&str, &str>) -> Vec<Value> {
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
        let mut value = Map::new();
        value.insert("role".to_owned(), Value::from(role));
        value.insert("content".to_owned(), Value::from(text.join("\n")));
        if !calls.is_empty() {
            let calls = calls
                .iter()
                .map(|call| json!({"function": {"name": call.name, "arguments": call.arguments}}))
                .collect();
            value.insert("tool_calls".to_owned(), Value::Array(calls));
        }
        out.push(Value::Object(value));
    }
    for result in results {
        let mut value = Map::new();
        value.insert("role".to_owned(), Value::from("tool"));
        if let Some(name) = names.get(result.call_id.as_str()) {
            value.insert("tool_name".to_owned(), Value::from(*name));
        }
        value.insert("content".to_owned(), Value::from(result.content.as_str()));
        out.push(Value::Object(value));
    }
    out
}

#[derive(Debug, Deserialize)]
pub struct WireReply {
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub message: Option<WireMessage>,
    #[serde(default)]
    pub done: bool,
    #[serde(default)]
    pub done_reason: Option<String>,
    #[serde(default)]
    pub prompt_eval_count: Option<u32>,
    #[serde(default)]
    pub eval_count: Option<u32>,
    #[serde(default)]
    pub error: Option<Value>,
}

#[derive(Debug, Default, Deserialize)]
pub struct WireMessage {
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub tool_calls: Option<Vec<WireCall>>,
}

#[derive(Debug, Deserialize)]
pub struct WireCall {
    pub function: WireFunction,
}

#[derive(Debug, Deserialize)]
pub struct WireFunction {
    pub name: String,
    #[serde(default)]
    pub arguments: Option<Value>,
}

pub fn finish_reason(reason: Option<&str>, has_calls: bool) -> FinishReason {
    match reason {
        Some("stop") | None if has_calls => FinishReason::ToolCalls,
        Some("stop") => FinishReason::Stop,
        Some("length") => FinishReason::Length,
        _ => FinishReason::Other,
    }
}

pub fn usage(reply: &WireReply) -> Usage {
    Usage { input_tokens: reply.prompt_eval_count, output_tokens: reply.eval_count }
}

pub fn arguments(value: Option<Value>, name: &str) -> Result<Value, ProviderError> {
    match value {
        None | Some(Value::Null) => Ok(Value::Object(Map::new())),
        Some(object @ Value::Object(_)) => Ok(object),
        Some(Value::String(text)) => serde_json::from_str(&text).map_err(|_| {
            invalid(format!("the arguments of tool call `{}` are not valid JSON", short(name)))
        }),
        Some(_) => {
            Err(invalid(format!("the arguments of tool call `{}` are not an object", short(name))))
        }
    }
}

pub fn completion(reply: &HttpResponse, ids: &IdSource) -> Result<Response, ProviderError> {
    let wire: WireReply = reply.json()?;
    if wire.error.is_some() {
        return Err(invalid("the endpoint answered with an error object and a success status"));
    }
    let message = wire.message.as_ref().ok_or_else(|| invalid("the reply has no message"))?;
    let mut parts = Vec::new();
    if let Some(text) = message.content.as_ref().filter(|text| !text.is_empty()) {
        parts.push(Part::Text { text: text.clone(), label: Sensitivity::Aggregate });
    }
    let mut calls = 0_usize;
    for call in message.tool_calls.iter().flatten() {
        parts.push(Part::ToolCall(ToolCall {
            id: ids.next(),
            name: call.function.name.clone(),
            arguments: arguments(call.function.arguments.clone(), &call.function.name)?,
            label: Sensitivity::Aggregate,
        }));
        calls += 1;
    }
    Ok(Response {
        message: Message::new(Role::Assistant, parts),
        finish: finish_reason(wire.done_reason.as_deref(), calls > 0),
        usage: usage(&wire),
        model: wire.model,
    })
}

#[derive(Debug, Deserialize)]
struct WireTags {
    models: Vec<WireTag>,
}

#[derive(Debug, Deserialize)]
struct WireTag {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    model: Option<String>,
}

pub fn lists_model(reply: &HttpResponse, wanted: &str) -> Result<bool, ProviderError> {
    let tags: WireTags = reply.json()?;
    let with_tag =
        if wanted.contains(':') { wanted.to_owned() } else { format!("{wanted}:latest") };
    Ok(tags.models.iter().any(|tag| {
        [tag.name.as_deref(), tag.model.as_deref()]
            .into_iter()
            .flatten()
            .any(|name| name == wanted || name == with_tag)
    }))
}

#[derive(Debug, Deserialize)]
struct WireShow {
    #[serde(default)]
    parameters: Option<String>,
    #[serde(default)]
    capabilities: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    pub num_ctx: Option<u32>,
    pub tools: Option<bool>,
    pub vision: Option<bool>,
}

pub fn shown(reply: &HttpResponse) -> Result<Shown, ProviderError> {
    let wire: WireShow = reply.json()?;
    let num_ctx = wire.parameters.as_deref().and_then(|text| {
        text.lines().find_map(|line| {
            let mut words = line.split_whitespace();
            (words.next() == Some("num_ctx")).then(|| words.next()?.parse().ok()).flatten()
        })
    });
    let has =
        |name: &str| wire.capabilities.as_ref().map(|list| list.iter().any(|item| item == name));
    Ok(Shown { num_ctx, tools: has("tools"), vision: has("vision") })
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use sysora_provider::{
        ErrorKind, FinishReason, Message, Part, Request, ResponseFormat, Role, Sensitivity,
        ToolCall, ToolChoice, ToolSpec, Usage,
    };
    use sysora_provider_http::Response as HttpResponse;

    use super::{Shown, chat_body, completion, finish_reason, lists_model, shown};
    use crate::ids::IdSource;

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
    fn a_plain_request_is_not_streamed_and_has_no_options() {
        let request = Request::new(vec![
            Message::system("You observe hosts."),
            Message::user("How full is the disk?", Sensitivity::Aggregate),
        ]);
        let body = chat_body(&request, "m", None, false).unwrap();
        assert_eq!(
            body,
            json!({
                "model": "m",
                "stream": false,
                "messages": [
                    {"role": "system", "content": "You observe hosts."},
                    {"role": "user", "content": "How full is the disk?"}
                ]
            })
        );
    }

    #[test]
    fn options_and_formats_use_the_documented_names() {
        let mut request = Request::new(vec![Message::user("hi", Sensitivity::Aggregate)]);
        request.max_output_tokens = Some(128);
        request.temperature = Some(0.5);
        request.stop = vec!["END".to_owned()];
        request.response_format = ResponseFormat::JsonObject;
        let body = chat_body(&request, "m", Some(8192), true).unwrap();
        assert_eq!(body["stream"], true);
        assert_eq!(body["format"], "json");
        assert_eq!(
            body["options"],
            json!({"num_predict": 128, "temperature": 0.5, "stop": ["END"], "num_ctx": 8192})
        );
        let schema = json!({"type": "object", "properties": {"a": {"type": "integer"}}});
        request.response_format =
            ResponseFormat::JsonSchema { name: "a".to_owned(), schema: schema.clone() };
        assert_eq!(chat_body(&request, "m", None, false).unwrap()["format"], schema);
    }

    #[test]
    fn tool_choice_none_drops_the_tools_and_required_is_refused() {
        let mut request = Request::new(vec![Message::user("hi", Sensitivity::Aggregate)]);
        request.tools.push(tool());
        let body = chat_body(&request, "m", None, false).unwrap();
        assert_eq!(body["tools"][0]["function"]["name"], "lookup_usage");
        request.tool_choice = ToolChoice::None;
        assert!(chat_body(&request, "m", None, false).unwrap().get("tools").is_none());
        request.tool_choice = ToolChoice::Required;
        assert_eq!(
            chat_body(&request, "m", None, false).unwrap_err().kind(),
            ErrorKind::Unsupported
        );
    }

    #[test]
    fn a_tool_result_carries_the_name_of_the_call_it_answers() {
        let mut request = Request::new(vec![Message::user("disk?", Sensitivity::Aggregate)]);
        let call = ToolCall {
            id: "call_1".to_owned(),
            name: "lookup_usage".to_owned(),
            arguments: json!({"path": "/var"}),
            label: Sensitivity::Aggregate,
        };
        request.messages.push(Message::new(Role::Assistant, vec![Part::ToolCall(call)]));
        request.messages.push(Message::tool_result("call_1", "91% used", Sensitivity::Aggregate));
        request.messages.push(Message::tool_result("unknown", "x", Sensitivity::Aggregate));
        let body = chat_body(&request, "m", None, false).unwrap();
        assert_eq!(
            body["messages"][1],
            json!({"role": "assistant", "content": "", "tool_calls": [
                {"function": {"name": "lookup_usage", "arguments": {"path": "/var"}}}
            ]})
        );
        assert_eq!(
            body["messages"][2],
            json!({"role": "tool", "tool_name": "lookup_usage", "content": "91% used"})
        );
        assert_eq!(body["messages"][3], json!({"role": "tool", "content": "x"}));
    }

    #[test]
    fn an_answer_is_read_with_its_counts() {
        let response = completion(
            &reply(&json!({
                "model": "m",
                "created_at": "2025-01-01T00:00:00Z",
                "message": {"role": "assistant", "content": "The disk is 91% full."},
                "done_reason": "stop",
                "done": true,
                "total_duration": 5,
                "prompt_eval_count": 11,
                "eval_count": 7
            })),
            &IdSource::default(),
        )
        .unwrap();
        assert_eq!(response.text(), "The disk is 91% full.");
        assert_eq!(response.finish, FinishReason::Stop);
        assert_eq!(response.usage, Usage { input_tokens: Some(11), output_tokens: Some(7) });
    }

    #[test]
    fn tool_calls_get_unique_ids_and_object_arguments() {
        let ids = IdSource::default();
        let value = json!({
            "message": {"role": "assistant", "content": "", "tool_calls": [
                {"function": {"name": "lookup_usage", "arguments": {"path": "/var"}}},
                {"function": {"name": "other"}}
            ]},
            "done_reason": "stop",
            "done": true
        });
        let first = completion(&reply(&value), &ids).unwrap();
        let second = completion(&reply(&value), &ids).unwrap();
        let calls: Vec<_> = first.tool_calls().chain(second.tool_calls()).collect();
        let found: Vec<&str> = calls.iter().map(|call| call.id.as_str()).collect();
        assert_eq!(found, ["call_1", "call_2", "call_3", "call_4"]);
        assert_eq!(calls[0].arguments, json!({"path": "/var"}));
        assert_eq!(calls[1].arguments, json!({}));
        assert_eq!(first.finish, FinishReason::ToolCalls);
    }

    #[test]
    fn broken_replies_are_invalid_and_never_echo_their_content() {
        let cases = [
            json!({"done": true}),
            json!({"error": "sk-leak-0123456789", "done": true}),
            json!({"message": {"tool_calls": [{"function": {"name": "x", "arguments": "{broken"}}]}}),
            json!({"message": {"tool_calls": [{"function": {"name": "x", "arguments": 7}}]}}),
            json!({"message": {"content": 7}}),
        ];
        for case in cases {
            let error = completion(&reply(&case), &IdSource::default()).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidResponse, "{case}");
            assert!(!error.to_string().contains("0123456789"), "{error}");
        }
    }

    #[test]
    fn the_done_reasons_map_to_the_neutral_ones() {
        assert_eq!(finish_reason(Some("stop"), false), FinishReason::Stop);
        assert_eq!(finish_reason(Some("stop"), true), FinishReason::ToolCalls);
        assert_eq!(finish_reason(Some("length"), false), FinishReason::Length);
        assert_eq!(finish_reason(Some("load"), false), FinishReason::Other);
        assert_eq!(finish_reason(None, false), FinishReason::Other);
    }

    #[test]
    fn a_model_is_listed_by_name_with_or_without_the_default_tag() {
        let tags = reply(&json!({"models": [
            {"name": "llama3.2:latest", "model": "llama3.2:latest"},
            {"name": "qwen2.5:7b", "model": "qwen2.5:7b"}
        ]}));
        assert!(lists_model(&tags, "llama3.2").unwrap());
        assert!(lists_model(&tags, "llama3.2:latest").unwrap());
        assert!(lists_model(&tags, "qwen2.5:7b").unwrap());
        assert!(!lists_model(&tags, "qwen2.5").unwrap());
        assert!(!lists_model(&tags, "mistral").unwrap());
        assert!(lists_model(&reply(&json!({"models": "no"})), "x").is_err());
    }

    #[test]
    fn show_reads_the_context_parameter_and_the_capabilities() {
        let full = shown(&reply(&json!({
            "parameters": "stop \"<|eot|>\"\nnum_ctx                        4096\ntemperature 0.7",
            "model_info": {"llama.context_length": 131_072},
            "capabilities": ["completion", "tools"]
        })))
        .unwrap();
        assert_eq!(full, Shown { num_ctx: Some(4096), tools: Some(true), vision: Some(false) });
        let bare = shown(&reply(&json!({"modelfile": "FROM x"}))).unwrap();
        assert_eq!(bare, Shown::default());
        let odd = shown(&reply(&json!({"parameters": "num_ctx lots"}))).unwrap();
        assert_eq!(odd.num_ctx, None);
    }
}
