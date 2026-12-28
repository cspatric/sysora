use serde_json::{Value, json};

use crate::error::McpError;

pub const PROTOCOL_VERSION: &str = "2025-06-18";
pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;
pub const RATE_LIMITED: i64 = -32002;
pub const TOO_LARGE: i64 = -32003;

pub fn request(id: u64, method: &str, params: Value) -> Value {
    let mut message = json!({"jsonrpc": "2.0", "id": id, "method": method});
    message["params"] = params;
    message
}

pub fn notification(method: &str, params: Value) -> Value {
    let mut message = json!({"jsonrpc": "2.0", "method": method});
    message["params"] = params;
    message
}

pub fn success(id: &Value, result: Value) -> Value {
    let mut message = json!({"jsonrpc": "2.0", "id": id});
    message["result"] = result;
    message
}

pub fn failure(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

pub fn parse_bounded(bytes: &[u8], limit: usize) -> Result<Value, McpError> {
    if bytes.len() > limit {
        return Err(McpError::MessageTooLarge { size: bytes.len(), limit });
    }
    serde_json::from_slice(bytes).map_err(|error| McpError::Malformed(error.to_string()))
}

#[derive(Clone, Debug, PartialEq)]
pub enum Incoming {
    Request { id: Value, method: String, params: Value },
    Notification { method: String, params: Value },
    Response { id: Value, result: Value },
    Error { id: Value, code: i64, message: String },
}

pub fn classify(value: &Value) -> Result<Incoming, McpError> {
    let object =
        value.as_object().ok_or_else(|| McpError::Malformed("not an object".to_owned()))?;
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(McpError::Malformed("jsonrpc must be \"2.0\"".to_owned()));
    }
    let id = object.get("id").cloned().filter(|id| id.is_string() || id.is_number());
    let method = object.get("method").and_then(Value::as_str);
    let params = object.get("params").cloned().unwrap_or(Value::Null);
    match (id, method) {
        (Some(id), Some(method)) => Ok(Incoming::Request { id, method: method.to_owned(), params }),
        (None, Some(method)) if !object.contains_key("id") => {
            Ok(Incoming::Notification { method: method.to_owned(), params })
        }
        (Some(id), None) => match (object.get("result"), object.get("error")) {
            (Some(result), None) => Ok(Incoming::Response { id, result: result.clone() }),
            (None, Some(error)) => Ok(Incoming::Error {
                id,
                code: error.get("code").and_then(Value::as_i64).unwrap_or(INTERNAL_ERROR),
                message: error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("no message")
                    .chars()
                    .take(500)
                    .collect(),
            }),
            _ => Err(McpError::Malformed(
                "a response needs exactly one of result and error".to_owned(),
            )),
        },
        _ => Err(McpError::Malformed("not a request, notification or response".to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Incoming, classify, parse_bounded, request};

    #[test]
    fn messages_are_classified_strictly() {
        assert!(matches!(classify(&request(1, "ping", json!({}))), Ok(Incoming::Request { .. })));
        assert!(matches!(
            classify(&json!({"jsonrpc": "2.0", "method": "x"})),
            Ok(Incoming::Notification { .. })
        ));
        assert!(matches!(
            classify(&json!({"jsonrpc": "2.0", "id": 1, "result": {}})),
            Ok(Incoming::Response { .. })
        ));
        assert!(matches!(
            classify(&json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -1, "message": "m"}})),
            Ok(Incoming::Error { code: -1, .. })
        ));
        for bad in [
            json!([]),
            json!({"id": 1, "method": "x"}),
            json!({"jsonrpc": "1.0", "id": 1, "method": "x"}),
            json!({"jsonrpc": "2.0", "id": 1}),
            json!({"jsonrpc": "2.0", "id": 1, "result": 1, "error": {}}),
            json!({"jsonrpc": "2.0", "id": {"a": 1}, "method": "x"}),
            json!({"jsonrpc": "2.0", "id": null, "method": "x"}),
        ] {
            assert!(classify(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn size_and_depth_are_bounded_before_use() {
        assert!(parse_bounded(b"{\"a\":1}", 3).is_err());
        let deep = format!("{}{}", "[".repeat(5000), "]".repeat(5000));
        assert!(parse_bounded(deep.as_bytes(), 1 << 20).is_err());
        assert!(parse_bounded(b"{not json", 100).is_err());
        assert!(parse_bounded(b"{\"a\":1}", 100).is_ok());
    }
}
