use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sysora_tool::CancelToken;
use thiserror::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "part", rename_all = "snake_case")]
pub enum Part {
    Text { text: String },
    ToolCall { id: String, tool: String, arguments: Value },
    ToolResult { call: String, tool: String, content: String, error: bool, elided: bool },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub parts: Vec<Part>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ModelRequest {
    pub system: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolSpec>,
    pub max_output_tokens: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelCall {
    pub id: String,
    pub tool: String,
    pub arguments: Value,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stop {
    EndTurn,
    ToolUse,
    MaxTokens,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelResponse {
    pub text: String,
    pub calls: Vec<ModelCall>,
    pub usage: Usage,
    pub stop: Stop,
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum ModelError {
    #[error("the model is unavailable: {0}")]
    Unavailable(String),
    #[error("the model asked to wait {retry_after:?}")]
    RateLimited { retry_after: Duration },
    #[error("the request does not fit the context of the model")]
    ContextExceeded,
    #[error("the model refused the request as invalid: {0}")]
    InvalidRequest(String),
    #[error("the model rejected the credentials")]
    Authentication,
    #[error("the answer was withheld by a content filter")]
    ContentFiltered,
    #[error("the model took too long")]
    Timeout,
    #[error("the request was cancelled")]
    Cancelled,
}

pub trait LanguageModel: Send + Sync {
    fn complete(
        &self,
        request: &ModelRequest,
        cancel: &CancelToken,
    ) -> Result<ModelResponse, ModelError>;
}
