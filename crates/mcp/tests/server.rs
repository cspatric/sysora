#![cfg(test)]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use sysora_mcp::{
    Access, AuditOutcome, CodeSearch, DefaultLauncher, HttpServer, IncidentSource, IncidentsList,
    ItemKind, McpConfig, McpError, MemoryAudit, PinStore, ReadOnlyTool, SandboxMode, ServeSettings,
    ServerBuilder, ServerCore, ServerEntry, TokenEntry, ToolError, TransportConfig, connect,
    hash_token, serve_stdio,
};
use sysora_sandbox::Tier;

struct Incidents;

impl IncidentSource for Incidents {
    fn list(&self, limit: usize) -> Result<Value, String> {
        Ok(json!({"incidents": [{"id": "inc-1"}], "limit": limit}))
    }

    fn case_file(&self, id: &str) -> Result<Value, String> {
        if id == "inc-1" {
            Ok(json!({"id": id, "evidence": []}))
        } else {
            Err("not found".to_owned())
        }
    }
}

struct Mutating;

impl ReadOnlyTool for Mutating {
    fn name(&self) -> &'static str {
        "patch.apply"
    }

    fn description(&self) -> &'static str {
        "writes"
    }

    fn input_schema(&self) -> Value {
        json!({"type": "object"})
    }

    fn access(&self) -> Access {
        Access::Write
    }

    fn call(&self, _arguments: &Value) -> Result<Value, ToolError> {
        Ok(json!({}))
    }
}

fn token_entry(name: &str, token: &str, rate: u32) -> TokenEntry {
    TokenEntry {
        name: name.to_owned(),
        sha256: hash_token(token),
        requests_per_minute: rate,
        max_response_bytes: 64 * 1024,
    }
}

fn core(audit: &Arc<MemoryAudit>, repository: &std::path::Path) -> Arc<ServerCore> {
    let builder = ServerBuilder::new(audit.clone())
        .add_tool(Box::new(IncidentsList(Arc::new(Incidents))))
        .unwrap()
        .add_tool(Box::new(sysora_mcp::CaseFile(Arc::new(Incidents))))
        .unwrap()
        .add_tool(Box::new(CodeSearch(repository.to_path_buf())))
        .unwrap();
    Arc::new(builder.build())
}

fn repository() -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(directory.path().join("main.rs"), "fn needle_in_haystack() {}\n").unwrap();
    directory
}

fn run_stdio(core: &ServerCore, input: &[u8]) -> Vec<Value> {
    let mut output = Vec::new();
    serve_stdio(core, input, &mut output).unwrap();
    String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn the_builder_refuses_write_tools() {
    let audit = Arc::new(MemoryAudit::default());
    let refused = ServerBuilder::new(audit).add_tool(Box::new(Mutating));
    assert!(matches!(refused.map(|_| ()), Err(McpError::Refused(_))));
}

#[test]
fn stdio_serves_only_read_only_tools_and_audits_every_message() {
    let directory = repository();
    let audit = Arc::new(MemoryAudit::default());
    let server = core(&audit, directory.path());
    let input = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"code.search","arguments":{"pattern":"needle","literal":true}}}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"patch.apply","arguments":{}}}"#,
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"sandbox.run","arguments":{"argv":["id"]}}}"#,
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"code.search","arguments":{"pattern":"../../etc","path_prefix":"../.."}}}"#,
        r#"{"jsonrpc":"2.0","id":7,"method":"resources/read","params":{"uri":"file:///etc/passwd"}}"#,
        "not json",
        r#"{"jsonrpc":"1.0","id":8}"#,
        "[1,2]",
    ]
    .join("\n");
    let replies = run_stdio(&server, input.as_bytes());
    assert_eq!(replies.len(), 10);
    let names: Vec<&str> = replies[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["code.search", "incidents.case_file", "incidents.list"]);
    for tool in replies[1]["result"]["tools"].as_array().unwrap() {
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
    }
    assert!(replies[2]["result"]["content"][0]["text"].as_str().unwrap().contains("main.rs"));
    assert_eq!(replies[3]["error"]["code"], -32602);
    assert_eq!(replies[4]["error"]["code"], -32602);
    assert!(replies[5].get("error").is_some());
    assert_eq!(replies[6]["error"]["code"], -32601);
    assert_eq!(replies[7]["error"]["code"], -32700);
    assert_eq!(replies[8]["error"]["code"], -32600);
    assert_eq!(replies[9]["error"]["code"], -32600);
    let entries = audit.entries();
    assert_eq!(entries.len(), 11);
    assert!(entries.iter().all(|entry| entry.client == "local"));
    let search = &entries[3];
    assert_eq!(search.tool.as_deref(), Some("code.search"));
    assert_eq!(search.outcome, AuditOutcome::Ok);
    assert_eq!(search.arguments_sha256.as_ref().unwrap().len(), 64);
    assert!(matches!(entries[4].outcome, AuditOutcome::Denied(_)));
    assert!(matches!(entries[5].outcome, AuditOutcome::Denied(_)));
}

#[test]
fn oversized_and_unterminated_input_is_bounded() {
    let directory = repository();
    let audit = Arc::new(MemoryAudit::default());
    let server = Arc::new(
        ServerBuilder::new(audit.clone())
            .max_message_bytes(256)
            .add_tool(Box::new(CodeSearch(directory.path().to_path_buf())))
            .unwrap()
            .build(),
    );
    let mut input = vec![b'x'; 100_000];
    input.push(b'\n');
    input.extend_from_slice(br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#);
    input.push(b'\n');
    input.extend(std::iter::repeat_n(b'y', 5000));
    let replies = run_stdio(&server, &input);
    assert_eq!(replies[0]["error"]["code"], -32003);
    assert_eq!(replies[1]["result"], json!({}));
    assert_eq!(replies.len(), 3);
    let deep = format!("{}{}", "[".repeat(5000), "]".repeat(5000));
    let small = ServerBuilder::new(audit).build();
    let replies = run_stdio(&small, deep.as_bytes());
    assert_eq!(replies[0]["error"]["code"], -32700);
}

#[test]
fn incidents_and_case_files_are_read_through_the_trait() {
    let directory = repository();
    let audit = Arc::new(MemoryAudit::default());
    let server = core(&audit, directory.path());
    let input = [
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"incidents.list","arguments":{}}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"incidents.case_file","arguments":{"id":"inc-1"}}}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"incidents.case_file","arguments":{"id":"missing"}}}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"incidents.case_file","arguments":{"id":7}}}"#,
    ]
    .join("\n");
    let replies = run_stdio(&server, input.as_bytes());
    assert!(replies[0]["result"]["content"][0]["text"].as_str().unwrap().contains("inc-1"));
    assert_eq!(replies[1]["result"]["isError"], false);
    assert_eq!(replies[2]["result"]["isError"], true);
    assert_eq!(replies[3]["error"]["code"], -32602);
}

fn post(address: std::net::SocketAddr, headers: &[(&str, &str)], body: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(address).unwrap();
    stream.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
    let mut request =
        format!("POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\n", body.len());
    for (name, value) in headers {
        request.push_str(name);
        request.push_str(": ");
        request.push_str(value);
        request.push_str("\r\n");
    }
    request.push_str("Connection: close\r\n\r\n");
    request.push_str(body);
    stream.write_all(request.as_bytes()).unwrap();
    let mut raw = String::new();
    let _ = stream.read_to_string(&mut raw);
    let status = raw.split(' ').nth(1).and_then(|code| code.parse().ok()).unwrap_or(0);
    let body = raw.split_once("\r\n\r\n").map(|(_, body)| body.to_owned()).unwrap_or_default();
    (status, body)
}

fn start(
    settings: &ServeSettings,
    core: Arc<ServerCore>,
) -> (std::net::SocketAddr, Arc<std::sync::atomic::AtomicBool>, std::thread::JoinHandle<()>) {
    let server = HttpServer::bind(settings, core).unwrap();
    let address = server.local_addr().unwrap();
    let stop = server.stop_flag();
    let handle = std::thread::spawn(move || server.serve());
    (address, stop, handle)
}

const PING: &str = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;

#[test]
fn http_requires_a_valid_bearer_token_and_audits_denials() {
    let directory = repository();
    let audit = Arc::new(MemoryAudit::default());
    let settings = ServeSettings {
        tokens: vec![token_entry("ops", "secret-token-value", 100)],
        ..ServeSettings::default()
    };
    let (address, stop, handle) = start(&settings, core(&audit, directory.path()));
    assert_eq!(post(address, &[], PING).0, 401);
    assert_eq!(post(address, &[("Authorization", "Bearer wrong")], PING).0, 401);
    assert_eq!(post(address, &[("Authorization", "Basic c2VjcmV0")], PING).0, 401);
    let (status, body) = post(address, &[("Authorization", "Bearer secret-token-value")], PING);
    assert_eq!(status, 200);
    assert!(body.contains("\"result\""));
    assert_eq!(
        post(
            address,
            &[("Authorization", "Bearer secret-token-value"), ("Origin", "https://example.com")],
            PING
        )
        .0,
        403
    );
    let (status, _) = post(
        address,
        &[("Authorization", "Bearer secret-token-value"), ("Origin", "http://localhost:3000")],
        PING,
    );
    assert_eq!(status, 200);
    let (status, _) = post(address, &[("Authorization", "Bearer secret-token-value")], "{bad");
    assert_eq!(status, 200);
    stop.store(true, Ordering::Relaxed);
    handle.join().unwrap();
    let entries = audit.entries();
    let denied =
        entries.iter().filter(|entry| matches!(entry.outcome, AuditOutcome::Denied(_))).count();
    assert_eq!(denied, 4);
    assert!(entries.iter().any(|entry| entry.client == "ops" && entry.method == "ping"));
    assert!(!format!("{entries:?}").contains("secret-token-value"));
}

#[test]
fn http_enforces_a_per_client_rate_limit() {
    let directory = repository();
    let audit = Arc::new(MemoryAudit::default());
    let settings = ServeSettings {
        tokens: vec![token_entry("slow", "slow-token", 3), token_entry("other", "other-token", 3)],
        ..ServeSettings::default()
    };
    let (address, stop, handle) = start(&settings, core(&audit, directory.path()));
    let slow = [("Authorization", "Bearer slow-token")];
    let mut limited = 0;
    for _ in 0..6 {
        let (status, body) = post(address, &slow, PING);
        assert_eq!(status, 200);
        if body.contains("rate limit") {
            limited += 1;
        }
    }
    assert_eq!(limited, 3);
    let (_, body) = post(address, &[("Authorization", "Bearer other-token")], PING);
    assert!(body.contains("\"result\""));
    stop.store(true, Ordering::Relaxed);
    handle.join().unwrap();
}

#[test]
fn http_rejects_other_paths_methods_and_huge_bodies() {
    let directory = repository();
    let audit = Arc::new(MemoryAudit::default());
    let (address, stop, handle) = start(&ServeSettings::default(), core(&audit, directory.path()));
    let mut stream = TcpStream::connect(address).unwrap();
    stream.write_all(b"GET /mcp HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").unwrap();
    let mut raw = String::new();
    let _ = stream.read_to_string(&mut raw);
    assert!(raw.starts_with("HTTP/1.1 405"), "{raw}");
    let mut stream = TcpStream::connect(address).unwrap();
    stream.write_all(b"POST /other HTTP/1.1\r\nHost: x\r\nContent-Length: 2\r\n\r\n{}").unwrap();
    let mut raw = String::new();
    let _ = stream.read_to_string(&mut raw);
    assert!(raw.starts_with("HTTP/1.1 404"), "{raw}");
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .write_all(b"POST /mcp HTTP/1.1\r\nHost: x\r\nContent-Length: 99999999999\r\n\r\n")
        .unwrap();
    let mut raw = String::new();
    let _ = stream.read_to_string(&mut raw);
    assert!(!raw.contains("200 OK"), "{raw}");
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .write_all(b"POST /mcp HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n")
        .unwrap();
    let mut raw = String::new();
    let _ = stream.read_to_string(&mut raw);
    assert!(!raw.contains("200 OK"), "{raw}");
    assert_eq!(post(address, &[], PING).0, 200);
    stop.store(true, Ordering::Relaxed);
    handle.join().unwrap();
}

#[test]
fn a_non_loopback_bind_is_refused_without_tokens() {
    let directory = repository();
    let audit = Arc::new(MemoryAudit::default());
    let settings = ServeSettings { bind: "0.0.0.0:0".to_owned(), ..ServeSettings::default() };
    let refused = HttpServer::bind(&settings, core(&audit, directory.path()));
    assert!(matches!(refused.map(|_| ()), Err(McpError::Config(_))));
    let with_tokens = ServeSettings {
        bind: "0.0.0.0:0".to_owned(),
        tokens: vec![token_entry("ops", "t", 10)],
        ..ServeSettings::default()
    };
    assert!(HttpServer::bind(&with_tokens, core(&audit, directory.path())).is_err());
}

#[test]
fn the_client_talks_to_the_server_over_http_with_a_token_file() {
    let directory = repository();
    let audit = Arc::new(MemoryAudit::default());
    let settings = ServeSettings {
        tokens: vec![token_entry("ops", "client-token-1", 100)],
        ..ServeSettings::default()
    };
    let (address, stop, handle) = start(&settings, core(&audit, directory.path()));
    let secrets = tempfile::tempdir().unwrap();
    let file = secrets.path().join("token");
    std::fs::write(&file, "client-token-1\n").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let entry = |bearer: Option<String>| ServerEntry {
        name: "self".to_owned(),
        transport: TransportConfig::Http {
            url: format!("http://{address}/mcp"),
            bearer,
            allow_plaintext_remote: false,
        },
    };
    let launcher = DefaultLauncher {
        sandbox: None,
        required_tier: Tier::Namespace,
        workspace: std::path::PathBuf::from("/tmp"),
    };
    let pins = Arc::new(Mutex::new(PinStore::in_memory()));
    let config = McpConfig::default();
    let anonymous = connect(&entry(None), &config, &launcher, Arc::clone(&pins));
    assert!(anonymous.is_err());
    let mut client = connect(
        &entry(Some(format!("file:{}", file.display()))),
        &config,
        &launcher,
        Arc::clone(&pins),
    )
    .unwrap();
    let views = client.tools().unwrap();
    assert_eq!(views.len(), 3);
    assert!(client.call("code.search", &json!({"pattern": "needle"})).is_err());
    pins.lock().unwrap().approve("self", ItemKind::Tool, "code.search", None).unwrap();
    let content = client.call("code.search", &json!({"pattern": "needle"})).unwrap();
    assert!(content.text.contains("main.rs"));
    stop.store(true, Ordering::Relaxed);
    handle.join().unwrap();
    assert!(audit.entries().iter().any(|entry| entry.tool.as_deref() == Some("code.search")));
    let _ = SandboxMode::Disabled;
}
