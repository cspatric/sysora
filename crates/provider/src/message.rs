use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::class::Sensitivity;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
    pub label: Sensitivity,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ToolResult {
    pub call_id: String,
    pub content: String,
    pub is_error: bool,
    pub label: Sensitivity,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Part {
    Text { text: String, label: Sensitivity },
    ToolCall(ToolCall),
    ToolResult(ToolResult),
}

impl Part {
    pub fn label(&self) -> Sensitivity {
        match self {
            Self::Text { label, .. } => *label,
            Self::ToolCall(call) => call.label,
            Self::ToolResult(result) => result.label,
        }
    }

    pub fn relabel(&mut self, label: Sensitivity) {
        match self {
            Self::Text { label: current, .. } => *current = label,
            Self::ToolCall(call) => call.label = label,
            Self::ToolResult(result) => result.label = label,
        }
    }

    pub fn for_each_text(&self, mut visit: impl FnMut(&str)) {
        match self {
            Self::Text { text, .. } => visit(text),
            Self::ToolCall(call) => {
                visit(&call.id);
                visit(&call.name);
                visit(&call.arguments.to_string());
            }
            Self::ToolResult(result) => {
                visit(&result.call_id);
                visit(&result.content);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Message {
    pub role: Role,
    pub parts: Vec<Part>,
}

impl Message {
    pub fn new(role: Role, parts: Vec<Part>) -> Self {
        Self { role, parts }
    }

    pub fn system(text: impl Into<String>) -> Self {
        Self::text(Role::System, text, Sensitivity::Aggregate)
    }

    pub fn user(text: impl Into<String>, label: Sensitivity) -> Self {
        Self::text(Role::User, text, label)
    }

    pub fn assistant(text: impl Into<String>, label: Sensitivity) -> Self {
        Self::text(Role::Assistant, text, label)
    }

    pub fn tool_result(
        call_id: impl Into<String>,
        content: impl Into<String>,
        label: Sensitivity,
    ) -> Self {
        let result =
            ToolResult { call_id: call_id.into(), content: content.into(), is_error: false, label };
        Self::new(Role::Tool, vec![Part::ToolResult(result)])
    }

    fn text(role: Role, text: impl Into<String>, label: Sensitivity) -> Self {
        Self::new(role, vec![Part::Text { text: text.into(), label }])
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolChoice {
    #[default]
    Auto,
    None,
    Required,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ResponseFormat {
    #[default]
    Text,
    JsonObject,
    JsonSchema {
        name: String,
        schema: Value,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Request {
    pub messages: Vec<Message>,
    pub tools: Vec<ToolSpec>,
    pub tool_choice: ToolChoice,
    pub response_format: ResponseFormat,
    pub max_output_tokens: Option<u32>,
    pub temperature: Option<f32>,
    pub stop: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct PartCounts {
    pub aggregate: u32,
    pub identifying: u32,
    pub restricted: u32,
    pub secret: u32,
}

impl PartCounts {
    pub fn add(&mut self, label: Sensitivity) {
        let slot = match label {
            Sensitivity::Aggregate => &mut self.aggregate,
            Sensitivity::Identifying => &mut self.identifying,
            Sensitivity::Restricted => &mut self.restricted,
            Sensitivity::Secret => &mut self.secret,
        };
        *slot = slot.saturating_add(1);
    }

    pub fn total(&self) -> u32 {
        self.aggregate
            .saturating_add(self.identifying)
            .saturating_add(self.restricted)
            .saturating_add(self.secret)
    }
}

impl Request {
    pub fn new(messages: Vec<Message>) -> Self {
        Self { messages, ..Self::default() }
    }

    pub fn parts(&self) -> impl Iterator<Item = (usize, usize, &Part)> {
        self.messages.iter().enumerate().flat_map(|(message, entry)| {
            entry.parts.iter().enumerate().map(move |(part, value)| (message, part, value))
        })
    }

    pub fn highest_label(&self) -> Option<Sensitivity> {
        self.parts().map(|(_, _, part)| part.label()).max()
    }

    pub fn counts(&self) -> PartCounts {
        let mut counts = PartCounts::default();
        for (_, _, part) in self.parts() {
            counts.add(part.label());
        }
        counts
    }

    pub fn for_each_text(&self, mut visit: impl FnMut(&str)) {
        for (_, _, part) in self.parts() {
            part.for_each_text(&mut visit);
        }
        for tool in &self.tools {
            visit(&tool.name);
            visit(&tool.description);
            visit(&tool.parameters.to_string());
        }
        for stop in &self.stop {
            visit(stop);
        }
    }

    pub fn content_bytes(&self) -> usize {
        let mut total = 0_usize;
        self.for_each_text(|text| total = total.saturating_add(text.len()));
        total
    }

    pub fn digest(&self) -> String {
        let mut hasher = Sha256::new();
        for (message, part, value) in self.parts() {
            let role = self.messages.get(message).map_or(0, |entry| entry.role as u8);
            feed(&mut hasher, &[role, label_tag(value.label())], &index_bytes(part));
            value.for_each_text(|text| feed(&mut hasher, b"t", text.as_bytes()));
        }
        for tool in &self.tools {
            feed(&mut hasher, b"n", tool.name.as_bytes());
            feed(&mut hasher, b"d", tool.description.as_bytes());
            feed(&mut hasher, b"p", tool.parameters.to_string().as_bytes());
        }
        feed(&mut hasher, b"o", format!("{:?}", self.max_output_tokens).as_bytes());
        feed(&mut hasher, b"x", format!("{:?}", self.temperature).as_bytes());
        hex(&hasher.finalize())
    }
}

fn index_bytes(index: usize) -> [u8; 8] {
    u64::try_from(index).unwrap_or(u64::MAX).to_le_bytes()
}

fn label_tag(label: Sensitivity) -> u8 {
    label as u8
}

fn feed(hasher: &mut Sha256, tag: &[u8], bytes: &[u8]) {
    hasher.update(tag);
    hasher.update(u64::try_from(bytes.len()).unwrap_or(u64::MAX).to_le_bytes());
    hasher.update(bytes);
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(char::from(DIGITS[usize::from(byte >> 4)]));
        text.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    text
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FinishReason {
    Stop,
    Length,
    ToolCalls,
    Filtered,
    Other,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Usage {
    pub input_tokens: Option<u32>,
    pub output_tokens: Option<u32>,
}

impl Usage {
    pub fn total(&self) -> Option<u64> {
        match (self.input_tokens, self.output_tokens) {
            (None, None) => None,
            (input, output) => {
                Some(u64::from(input.unwrap_or_default()) + u64::from(output.unwrap_or_default()))
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Response {
    pub message: Message,
    pub finish: FinishReason,
    pub usage: Usage,
    pub model: Option<String>,
}

impl Response {
    pub fn text(&self) -> String {
        self.message
            .parts
            .iter()
            .filter_map(|part| match part {
                Part::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    pub fn tool_calls(&self) -> impl Iterator<Item = &ToolCall> {
        self.message.parts.iter().filter_map(|part| match part {
            Part::ToolCall(call) => Some(call),
            _ => None,
        })
    }

    pub fn relabel(&mut self, label: Sensitivity) {
        for part in &mut self.message.parts {
            part.relabel(label);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        FinishReason, Message, Part, PartCounts, Request, Response, Role, ToolCall, Usage,
    };
    use crate::class::Sensitivity;

    fn sample() -> Request {
        let call = ToolCall {
            id: "call-1".to_owned(),
            name: "lookup".to_owned(),
            arguments: json!({"host": "alpha"}),
            label: Sensitivity::Identifying,
        };
        Request::new(vec![
            Message::system("You are an observer."),
            Message::user("What changed?", Sensitivity::Aggregate),
            Message::new(Role::Assistant, vec![Part::ToolCall(call)]),
            Message::tool_result("call-1", "cpu 91%", Sensitivity::Restricted),
        ])
    }

    #[test]
    fn counts_and_the_highest_label_follow_every_part() {
        let request = sample();
        assert_eq!(
            request.counts(),
            PartCounts { aggregate: 2, identifying: 1, restricted: 1, secret: 0 }
        );
        assert_eq!(request.counts().total(), 4);
        assert_eq!(request.highest_label(), Some(Sensitivity::Restricted));
        assert_eq!(Request::default().highest_label(), None);
    }

    #[test]
    fn the_digest_changes_with_the_content_the_label_and_the_role() {
        let base = sample().digest();
        assert_eq!(base.len(), 64);
        assert_eq!(base, sample().digest());
        let mut text = sample();
        text.messages[1] = Message::user("What changed now?", Sensitivity::Aggregate);
        assert_ne!(text.digest(), base);
        let mut label = sample();
        label.messages[1] = Message::user("What changed?", Sensitivity::Identifying);
        assert_ne!(label.digest(), base);
        let mut role = sample();
        role.messages[1] = Message::assistant("What changed?", Sensitivity::Aggregate);
        assert_ne!(role.digest(), base);
    }

    #[test]
    fn content_bytes_count_text_tool_arguments_and_tool_definitions() {
        let request = sample();
        assert!(request.content_bytes() > "You are an observer.What changed?cpu 91%".len());
    }

    #[test]
    fn a_response_exposes_its_text_and_calls_and_can_be_relabelled() {
        let call = ToolCall {
            id: "c".to_owned(),
            name: "n".to_owned(),
            arguments: json!({}),
            label: Sensitivity::Aggregate,
        };
        let mut response = Response {
            message: Message::new(
                Role::Assistant,
                vec![
                    Part::Text { text: "one ".to_owned(), label: Sensitivity::Aggregate },
                    Part::ToolCall(call),
                    Part::Text { text: "two".to_owned(), label: Sensitivity::Aggregate },
                ],
            ),
            finish: FinishReason::ToolCalls,
            usage: Usage { input_tokens: Some(3), output_tokens: None },
            model: None,
        };
        assert_eq!(response.text(), "one two");
        assert_eq!(response.tool_calls().count(), 1);
        response.relabel(Sensitivity::Restricted);
        assert!(response.message.parts.iter().all(|part| part.label() == Sensitivity::Restricted));
        assert_eq!(response.usage.total(), Some(3));
        assert_eq!(Usage::default().total(), None);
    }
}
