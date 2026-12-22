use std::sync::{Arc, Mutex};

use serde_json::Value;

use crate::client::ManagedServer;
use crate::error::McpError;
use crate::untrusted::UntrustedContent;

pub trait ExternalToolInvoker: Send + Sync {
    fn invoke(&self, arguments: &Value) -> Result<UntrustedContent, McpError>;
}

#[derive(Clone)]
pub struct ExternalTool {
    pub qualified_name: String,
    pub description: String,
    pub input_schema: Value,
    pub invoker: Arc<dyn ExternalToolInvoker>,
}

pub trait ToolRegistry {
    fn register(&mut self, tool: ExternalTool) -> Result<(), String>;
}

struct ServerTool {
    server: Arc<Mutex<ManagedServer>>,
    tool: String,
}

impl ExternalToolInvoker for ServerTool {
    fn invoke(&self, arguments: &Value) -> Result<UntrustedContent, McpError> {
        let mut server = self
            .server
            .lock()
            .map_err(|_| McpError::State("the server handle is poisoned".to_owned()))?;
        server.call(&self.tool, arguments)
    }
}

pub fn register_approved(
    server: &Arc<Mutex<ManagedServer>>,
    registry: &mut dyn ToolRegistry,
) -> Result<usize, McpError> {
    let (name, views) = {
        let mut guard = server
            .lock()
            .map_err(|_| McpError::State("the server handle is poisoned".to_owned()))?;
        let name = guard.name().to_owned();
        (name, guard.tools()?)
    };
    let mut registered = 0;
    for view in views.into_iter().filter(|view| view.status == "approved") {
        let tool = ExternalTool {
            qualified_name: format!("mcp.{name}.{}", view.name),
            description: view.description,
            input_schema: Value::Null,
            invoker: Arc::new(ServerTool { server: Arc::clone(server), tool: view.name }),
        };
        if registry.register(tool).is_ok() {
            registered += 1;
        }
    }
    Ok(registered)
}

opaque_debug!(ExternalTool);
