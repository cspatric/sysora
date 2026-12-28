mod audit;
mod auth;
mod http_server;
mod quota;
mod stdio;
mod tools;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::error::McpError;
use crate::pins::sha256_hex;
use crate::rpc::{self, Incoming, classify};
use crate::untrusted::clip_text;

pub use audit::{AuditEntry, AuditOutcome, AuditSink, JsonLinesAudit, MemoryAudit};
pub use auth::{Auth, Caller, bearer_token, constant_time_eq, generate_token, hash_token};
pub use http_server::HttpServer;
pub use quota::RateLimiter;
pub use stdio::serve_stdio;
pub use tools::{
    CaseFile, CodeLog, CodeSearch, IncidentSource, IncidentsList, ProbeBudget, ProbeInfo,
    ProbeRunner, ProbesList, ProbesRun,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    ReadOnly,
    Write,
}

#[derive(Debug)]
pub enum ToolError {
    InvalidArguments(String),
    Failed(String),
}

pub trait ReadOnlyTool: Send + Sync {
    fn name(&self) -> &str;
    fn description(&self) -> &str;
    fn input_schema(&self) -> Value;
    fn access(&self) -> Access {
        Access::ReadOnly
    }
    fn call(&self, arguments: &Value) -> Result<Value, ToolError>;
}

type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

pub struct ServerCore {
    tools: BTreeMap<String, Box<dyn ReadOnlyTool>>,
    audit: Arc<dyn AuditSink>,
    limiter: RateLimiter,
    clock: Clock,
    max_message_bytes: usize,
}

impl std::fmt::Debug for ServerCore {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ServerCore")
            .field("tools", &self.tools.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

pub struct ServerBuilder {
    tools: BTreeMap<String, Box<dyn ReadOnlyTool>>,
    audit: Arc<dyn AuditSink>,
    clock: Clock,
    max_message_bytes: usize,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
}

impl ServerBuilder {
    pub fn new(audit: Arc<dyn AuditSink>) -> Self {
        Self {
            tools: BTreeMap::new(),
            audit,
            clock: Arc::new(now_ms),
            max_message_bytes: 1024 * 1024,
        }
    }

    #[must_use]
    pub fn clock(mut self, clock: Clock) -> Self {
        self.clock = clock;
        self
    }

    #[must_use]
    pub fn max_message_bytes(mut self, limit: usize) -> Self {
        self.max_message_bytes = limit;
        self
    }

    pub fn add_tool(mut self, tool: Box<dyn ReadOnlyTool>) -> Result<Self, McpError> {
        if tools::access_of(tool.as_ref()) != Access::ReadOnly {
            return Err(McpError::Refused(format!(
                "{} is not read-only and this server serves no write tools",
                tool.name()
            )));
        }
        let name = tool.name().to_owned();
        let valid = !name.is_empty()
            && name.len() <= 64
            && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte));
        if !valid || self.tools.contains_key(&name) {
            return Err(McpError::Config(format!("tool name {name:?} is invalid or repeated")));
        }
        self.tools.insert(name, tool);
        Ok(self)
    }

    pub fn build(self) -> ServerCore {
        ServerCore {
            tools: self.tools,
            audit: self.audit,
            limiter: RateLimiter::new(),
            clock: self.clock,
            max_message_bytes: self.max_message_bytes,
        }
    }
}

opaque_debug!(ServerBuilder);

struct Handled {
    reply: Option<Value>,
    tool: Option<String>,
    arguments_sha256: Option<String>,
    outcome: AuditOutcome,
}

impl ServerCore {
    pub fn tool_names(&self) -> Vec<String> {
        self.tools.keys().cloned().collect()
    }

    pub fn max_message_bytes(&self) -> usize {
        self.max_message_bytes
    }

    pub fn audit_denied(&self, client: &str, method: &str, reason: &str) {
        self.audit.record(&AuditEntry {
            timestamp_ms: (self.clock)(),
            client: client.to_owned(),
            method: method.to_owned(),
            tool: None,
            arguments_sha256: None,
            outcome: AuditOutcome::Denied(reason.to_owned()),
            response_bytes: 0,
        });
    }

    pub fn handle_bytes(&self, caller: &Caller, bytes: &[u8]) -> Option<Vec<u8>> {
        let parsed = rpc::parse_bounded(bytes, self.max_message_bytes);
        let (method, handled) = match parsed {
            Err(error) => {
                let code = if matches!(error, McpError::MessageTooLarge { .. }) {
                    rpc::TOO_LARGE
                } else {
                    rpc::PARSE_ERROR
                };
                (
                    "<unparsed>".to_owned(),
                    Handled {
                        reply: Some(rpc::failure(&Value::Null, code, &error.to_string())),
                        tool: None,
                        arguments_sha256: None,
                        outcome: AuditOutcome::Error(error.to_string()),
                    },
                )
            }
            Ok(value) => self.handle_value(caller, &value),
        };
        let mut body = handled.reply.map(|reply| reply.to_string().into_bytes());
        if let Some(bytes) = &body
            && bytes.len() > caller.max_response_bytes
        {
            body = Some(
                rpc::failure(
                    &Value::Null,
                    rpc::TOO_LARGE,
                    "the response is over the limit for this client",
                )
                .to_string()
                .into_bytes(),
            );
        }
        self.audit.record(&AuditEntry {
            timestamp_ms: (self.clock)(),
            client: caller.name.clone(),
            method,
            tool: handled.tool,
            arguments_sha256: handled.arguments_sha256,
            outcome: handled.outcome,
            response_bytes: body.as_ref().map_or(0, Vec::len),
        });
        body
    }

    fn handle_value(&self, caller: &Caller, value: &Value) -> (String, Handled) {
        let incoming = match classify(value) {
            Ok(incoming) => incoming,
            Err(error) => {
                return (
                    "<invalid>".to_owned(),
                    Handled {
                        reply: Some(rpc::failure(
                            &Value::Null,
                            rpc::INVALID_REQUEST,
                            &error.to_string(),
                        )),
                        tool: None,
                        arguments_sha256: None,
                        outcome: AuditOutcome::Error(error.to_string()),
                    },
                );
            }
        };
        match incoming {
            Incoming::Notification { method, .. } => (
                method,
                Handled {
                    reply: None,
                    tool: None,
                    arguments_sha256: None,
                    outcome: AuditOutcome::Ok,
                },
            ),
            Incoming::Response { .. } | Incoming::Error { .. } => (
                "<response>".to_owned(),
                Handled {
                    reply: None,
                    tool: None,
                    arguments_sha256: None,
                    outcome: AuditOutcome::Denied(
                        "this server does not accept responses".to_owned(),
                    ),
                },
            ),
            Incoming::Request { id, method, params } => {
                if !self.limiter.allow(&caller.name, caller.requests_per_minute, (self.clock)()) {
                    let handled = Handled {
                        reply: Some(rpc::failure(&id, rpc::RATE_LIMITED, "rate limit exceeded")),
                        tool: None,
                        arguments_sha256: None,
                        outcome: AuditOutcome::Denied("rate limit".to_owned()),
                    };
                    return (method, handled);
                }
                let handled = self.dispatch(&id, &method, &params);
                (method, handled)
            }
        }
    }

    fn dispatch(&self, id: &Value, method: &str, params: &Value) -> Handled {
        let simple = |result: Value| Handled {
            reply: Some(rpc::success(id, result)),
            tool: None,
            arguments_sha256: None,
            outcome: AuditOutcome::Ok,
        };
        match method {
            "initialize" => simple(json!({
                "protocolVersion": rpc::PROTOCOL_VERSION,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "sysora", "version": env!("CARGO_PKG_VERSION")},
            })),
            "ping" => simple(json!({})),
            "tools/list" => {
                let tools: Vec<Value> = self
                    .tools
                    .values()
                    .map(|tool| {
                        json!({
                            "name": tool.name(),
                            "description": tool.description(),
                            "inputSchema": tool.input_schema(),
                            "annotations": {"readOnlyHint": true, "destructiveHint": false, "openWorldHint": false},
                        })
                    })
                    .collect();
                simple(json!({"tools": tools}))
            }
            "tools/call" => self.call_tool(id, params),
            _ => Handled {
                reply: Some(rpc::failure(id, rpc::METHOD_NOT_FOUND, "method not found")),
                tool: None,
                arguments_sha256: None,
                outcome: AuditOutcome::Denied(format!("method {method:?} is not served")),
            },
        }
    }

    fn call_tool(&self, id: &Value, params: &Value) -> Handled {
        let name = params.get("name").and_then(Value::as_str).unwrap_or("").to_owned();
        let arguments = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
        let digest = Some(sha256_hex(arguments.to_string().as_bytes()));
        let denied = |code: i64, message: &str, outcome: AuditOutcome| Handled {
            reply: Some(rpc::failure(id, code, message)),
            tool: Some(name.clone()),
            arguments_sha256: digest.clone(),
            outcome,
        };
        let Some(tool) = self.tools.get(&name) else {
            return denied(
                rpc::INVALID_PARAMS,
                "unknown tool",
                AuditOutcome::Denied("unknown tool".to_owned()),
            );
        };
        if !arguments.is_object() {
            return denied(
                rpc::INVALID_PARAMS,
                "arguments must be an object",
                AuditOutcome::Error("arguments".to_owned()),
            );
        }
        match tool.call(&arguments) {
            Ok(value) => {
                let (text, truncated) = clip_text(&value.to_string(), 1024 * 1024);
                let mut result =
                    json!({"content": [{"type": "text", "text": text}], "isError": false});
                if truncated {
                    result["truncated"] = json!(true);
                }
                Handled {
                    reply: Some(rpc::success(id, result)),
                    tool: Some(name),
                    arguments_sha256: digest,
                    outcome: AuditOutcome::Ok,
                }
            }
            Err(ToolError::InvalidArguments(message)) => {
                denied(rpc::INVALID_PARAMS, &message, AuditOutcome::Error(message.clone()))
            }
            Err(ToolError::Failed(message)) => {
                let result =
                    json!({"content": [{"type": "text", "text": message}], "isError": true});
                Handled {
                    reply: Some(rpc::success(id, result)),
                    tool: Some(name),
                    arguments_sha256: digest,
                    outcome: AuditOutcome::Error(message),
                }
            }
        }
    }
}
