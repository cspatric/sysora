use serde::{Deserialize, Serialize};

use crate::error::McpError;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct McpLimits {
    pub max_message_bytes: usize,
    pub max_tools: usize,
    pub max_description_bytes: usize,
    pub max_schema_bytes: usize,
    pub max_result_bytes: usize,
    pub max_pages: usize,
    pub request_timeout_secs: u64,
    pub max_stderr_bytes: usize,
}

impl Default for McpLimits {
    fn default() -> Self {
        Self {
            max_message_bytes: 1024 * 1024,
            max_tools: 256,
            max_description_bytes: 8 * 1024,
            max_schema_bytes: 32 * 1024,
            max_result_bytes: 256 * 1024,
            max_pages: 8,
            request_timeout_secs: 30,
            max_stderr_bytes: 64 * 1024,
        }
    }
}

impl McpLimits {
    pub fn validate(&self) -> Result<(), McpError> {
        let checks = [
            ("max_message_bytes", self.max_message_bytes, 16 * 1024 * 1024),
            ("max_tools", self.max_tools, 4096),
            ("max_description_bytes", self.max_description_bytes, 256 * 1024),
            ("max_schema_bytes", self.max_schema_bytes, 1024 * 1024),
            ("max_result_bytes", self.max_result_bytes, 16 * 1024 * 1024),
            ("max_pages", self.max_pages, 64),
            ("max_stderr_bytes", self.max_stderr_bytes, 1024 * 1024),
        ];
        for (name, value, maximum) in checks {
            if value == 0 || value > maximum {
                return Err(McpError::Config(format!("{name} must be 1 to {maximum}")));
            }
        }
        if self.request_timeout_secs == 0 || self.request_timeout_secs > 600 {
            return Err(McpError::Config("request_timeout_secs must be 1 to 600".to_owned()));
        }
        Ok(())
    }
}
