use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde::Serialize;
use serde_json::{Value, json};

use crate::config::{McpConfig, ServerEntry, TransportConfig};
use crate::error::McpError;
use crate::launcher::{ServerLauncher, StdioSpec};
use crate::limits::McpLimits;
use crate::pins::{ItemKind, PinStatus, PinStore, fingerprint};
use crate::rpc::{self, Incoming, classify};
use crate::secret::CredentialRef;
use crate::transport::{HttpTransport, StdioTransport, Transport};
use crate::untrusted::{UntrustedContent, clip_text};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RemoteTool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub fingerprint: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RemoteResource {
    pub uri: String,
    pub name: String,
    pub description: String,
    pub fingerprint: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ServerInfo {
    pub name: String,
    pub version: String,
    pub protocol_version: String,
}

pub struct McpClient {
    transport: Box<dyn Transport>,
    limits: McpLimits,
    next_id: u64,
}

fn text_field(value: &Value, key: &str, limit: usize) -> String {
    clip_text(value.get(key).and_then(Value::as_str).unwrap_or(""), limit).0
}

impl McpClient {
    pub fn new(transport: Box<dyn Transport>, limits: &McpLimits) -> Self {
        Self { transport, limits: limits.clone(), next_id: 1 }
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, McpError> {
        let id = self.next_id;
        self.next_id += 1;
        let reply = self.transport.call(&rpc::request(id, method, params), id)?;
        match classify(&reply)? {
            Incoming::Response { result, .. } => Ok(result),
            Incoming::Error { code, message, .. } => Err(McpError::Remote { code, message }),
            _ => Err(McpError::Malformed("unexpected reply".to_owned())),
        }
    }

    pub fn initialize(&mut self) -> Result<ServerInfo, McpError> {
        let result = self.call(
            "initialize",
            json!({
                "protocolVersion": rpc::PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {"name": "sysora", "version": env!("CARGO_PKG_VERSION")},
            }),
        )?;
        self.transport.notify(&rpc::notification("notifications/initialized", json!({})))?;
        let info = result.get("serverInfo").cloned().unwrap_or(Value::Null);
        Ok(ServerInfo {
            name: text_field(&info, "name", 128),
            version: text_field(&info, "version", 64),
            protocol_version: text_field(&result, "protocolVersion", 32),
        })
    }

    fn pages(&mut self, method: &str, key: &str) -> Result<Vec<Value>, McpError> {
        let mut items = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..self.limits.max_pages {
            let params =
                cursor.as_ref().map_or_else(|| json!({}), |cursor| json!({"cursor": cursor}));
            let result = self.call(method, params)?;
            let page = result
                .get(key)
                .and_then(Value::as_array)
                .ok_or_else(|| McpError::Malformed(format!("{key} is not a list")))?;
            items.extend(page.iter().cloned());
            if items.len() > self.limits.max_tools {
                return Err(McpError::TooMany(format!(
                    "more than {} {key}",
                    self.limits.max_tools
                )));
            }
            cursor = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .map(|cursor| cursor.chars().take(512).collect());
            if cursor.is_none() {
                return Ok(items);
            }
        }
        Err(McpError::TooMany(format!("more than {} pages of {key}", self.limits.max_pages)))
    }

    pub fn list_tools(&mut self) -> Result<Vec<RemoteTool>, McpError> {
        let mut tools = Vec::new();
        for item in self.pages("tools/list", "tools")? {
            let name = item.get("name").and_then(Value::as_str).unwrap_or("");
            let valid = !name.is_empty()
                && name.len() <= 128
                && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte));
            if !valid {
                continue;
            }
            let description = item.get("description").and_then(Value::as_str).unwrap_or("");
            let schema = item.get("inputSchema").cloned().unwrap_or(Value::Null);
            if description.len() > self.limits.max_description_bytes
                || schema.to_string().len() > self.limits.max_schema_bytes
            {
                return Err(McpError::TooMany(format!(
                    "the description of {name} is over the limit"
                )));
            }
            let fingerprint = fingerprint(ItemKind::Tool, name, description, &schema);
            tools.push(RemoteTool {
                name: name.to_owned(),
                description: description.to_owned(),
                input_schema: schema,
                fingerprint,
            });
        }
        Ok(tools)
    }

    pub fn list_resources(&mut self) -> Result<Vec<RemoteResource>, McpError> {
        let mut resources = Vec::new();
        for item in self.pages("resources/list", "resources")? {
            let uri = item.get("uri").and_then(Value::as_str).unwrap_or("");
            if uri.is_empty() || uri.len() > 512 {
                continue;
            }
            let name = text_field(&item, "name", 128);
            let description = item.get("description").and_then(Value::as_str).unwrap_or("");
            if description.len() > self.limits.max_description_bytes {
                return Err(McpError::TooMany(format!(
                    "the description of {uri} is over the limit"
                )));
            }
            let fingerprint =
                fingerprint(ItemKind::Resource, uri, description, &json!({"name": name}));
            resources.push(RemoteResource {
                uri: uri.to_owned(),
                name,
                description: description.to_owned(),
                fingerprint,
            });
        }
        Ok(resources)
    }

    pub fn call_tool(
        &mut self,
        name: &str,
        arguments: &Value,
    ) -> Result<(String, bool, bool), McpError> {
        let result = self.call("tools/call", json!({"name": name, "arguments": arguments}))?;
        let is_error = result.get("isError").and_then(Value::as_bool).unwrap_or(false);
        let mut text = String::new();
        for part in result.get("content").and_then(Value::as_array).into_iter().flatten().take(64) {
            if !text.is_empty() {
                text.push('\n');
            }
            match (
                part.get("type").and_then(Value::as_str),
                part.get("text").and_then(Value::as_str),
            ) {
                (Some("text"), Some(body)) => text.push_str(body),
                (kind, _) => {
                    text.push_str("[non-text content of type ");
                    text.extend(kind.unwrap_or("unknown").chars().take(32));
                    text.push_str(" omitted]");
                }
            }
        }
        let (clipped, truncated) = clip_text(&text, self.limits.max_result_bytes);
        Ok((clipped, truncated, is_error))
    }

    pub fn diagnostics(&self) -> String {
        self.transport.diagnostics()
    }

    pub fn close(&mut self) {
        self.transport.close();
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ToolView {
    pub name: String,
    pub description: String,
    pub status: String,
    pub fingerprint: String,
}

pub struct ManagedServer {
    name: String,
    client: McpClient,
    pins: Arc<Mutex<PinStore>>,
    info: ServerInfo,
}

fn status_label(status: &PinStatus) -> &'static str {
    match status {
        PinStatus::Approved => "approved",
        PinStatus::NotApproved => "not_approved",
        PinStatus::Changed { .. } => "changed",
    }
}

fn lock(pins: &Mutex<PinStore>) -> Result<std::sync::MutexGuard<'_, PinStore>, McpError> {
    pins.lock().map_err(|_| McpError::State("the pin store is poisoned".to_owned()))
}

pub fn connect(
    entry: &ServerEntry,
    config: &McpConfig,
    launcher: &dyn ServerLauncher,
    pins: Arc<Mutex<PinStore>>,
) -> Result<ManagedServer, McpError> {
    let transport: Box<dyn Transport> = match &entry.transport {
        TransportConfig::Stdio { command, args, env, read_only_paths, sandbox } => {
            let spec = StdioSpec {
                command: command.clone(),
                args: args.clone(),
                env: env.clone(),
                read_only_paths: read_only_paths.clone(),
                sandbox: *sandbox,
            };
            Box::new(StdioTransport::new(launcher.launch(&entry.name, &spec)?, &config.limits))
        }
        TransportConfig::Http { url, bearer, .. } => {
            let secret = bearer
                .as_deref()
                .map(|reference| CredentialRef::parse(reference)?.resolve())
                .transpose()?;
            Box::new(HttpTransport::new(url, secret, &config.limits)?)
        }
    };
    let mut client = McpClient::new(transport, &config.limits);
    let info = client.initialize()?;
    let mut server = ManagedServer { name: entry.name.clone(), client, pins, info };
    server.refresh()?;
    Ok(server)
}

impl ManagedServer {
    pub fn info(&self) -> &ServerInfo {
        &self.info
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    fn refresh(&mut self) -> Result<Vec<(RemoteTool, PinStatus)>, McpError> {
        let tools = self.client.list_tools()?;
        let mut pins = lock(&self.pins)?;
        let mut observed = Vec::new();
        for tool in tools {
            let status = pins.observe(&self.name, ItemKind::Tool, &tool.name, &tool.fingerprint)?;
            observed.push((tool, status));
        }
        Ok(observed)
    }

    pub fn tools(&mut self) -> Result<Vec<ToolView>, McpError> {
        Ok(self
            .refresh()?
            .into_iter()
            .map(|(tool, status)| ToolView {
                name: tool.name,
                description: tool.description,
                status: status_label(&status).to_owned(),
                fingerprint: tool.fingerprint,
            })
            .collect())
    }

    pub fn resources(&mut self) -> Result<Vec<RemoteResource>, McpError> {
        let resources = self.client.list_resources()?;
        let mut pins = lock(&self.pins)?;
        for resource in &resources {
            pins.observe(&self.name, ItemKind::Resource, &resource.uri, &resource.fingerprint)?;
        }
        Ok(resources)
    }

    pub fn call(&mut self, tool: &str, arguments: &Value) -> Result<UntrustedContent, McpError> {
        let current: BTreeMap<String, (RemoteTool, PinStatus)> = self
            .refresh()?
            .into_iter()
            .map(|(tool, status)| (tool.name.clone(), (tool, status)))
            .collect();
        let Some((_, status)) = current.get(tool) else {
            return Err(McpError::UnknownTool(tool.to_owned()));
        };
        match status {
            PinStatus::Approved => {}
            PinStatus::NotApproved => {
                return Err(McpError::NotApproved(
                    tool.to_owned(),
                    "it has not been approved by the operator".to_owned(),
                ));
            }
            PinStatus::Changed { approved, observed } => {
                return Err(McpError::NotApproved(
                    tool.to_owned(),
                    format!(
                        "its description changed from {approved} to {observed} and must be approved again"
                    ),
                ));
            }
        }
        let (text, truncated, is_error) = self.client.call_tool(tool, arguments)?;
        Ok(UntrustedContent {
            source: format!("mcp:{}:{tool}", self.name),
            text,
            truncated,
            is_error,
        })
    }

    pub fn diagnostics(&self) -> String {
        self.client.diagnostics()
    }

    pub fn close(&mut self) {
        self.client.close();
    }
}

opaque_debug!(McpClient, ManagedServer);
