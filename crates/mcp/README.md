# sysora-mcp

A Model Context Protocol client with pinned tool descriptions and a read-only server. Everything is synchronous, dependency-light and bounded. Full description in `docs/adr/0048-mcp-client-and-server.md`.

## Client

- Transports: stdio (a child process, optionally started inside `sysora-sandbox`) and streamable HTTP over plain `http` (`https` is refused as unsupported, there is no TLS here).
- Servers come from a strict allowlist (`ServerEntry`), nothing is discovered. Stdio servers get an explicit environment only.
- Every tool and resource description, schema and name is fingerprinted with SHA-256 and pinned in a `PinStore`. A new item is `not_approved`, a changed one is `changed`, and neither can be called until an operator approves the reviewed fingerprint. The check runs again before every call.
- Every result is returned as `UntrustedContent`: text only, bounded, marked with its source, and the marker cannot be closed from inside the content.
- Limits (`McpLimits`): message size, number of tools and pages, description and schema size, result size, request timeout, stderr capture, JSON depth. A server that exceeds one is an error, never truncated silently into a success.
- Requests from the server (sampling, roots, elicitation) are declined.

## Server

`ServerBuilder` accepts only tools whose `access()` is `Access::ReadOnly` and refuses the rest, so there is no write tool to enable. Built-in tools: `incidents.list`, `incidents.case_file`, `probes.list`, `probes.run` (through the `ProbeRunner` trait with a fixed `ProbeBudget`), `code.search` and `code.log`.

- `serve_stdio` serves one local client, `HttpServer` serves `POST /mcp` on a loopback address with bearer tokens stored as SHA-256 and compared in constant time. A non-loopback bind needs tokens and an explicit plaintext opt-in.
- Per-client token buckets, a response size cap per client, a connection cap, loopback-only `Origin`, and an audit entry (client, method, tool, argument digest, outcome, size) for every message including denials. Arguments and tokens are never recorded.

```rust,no_run
use std::sync::Arc;
use sysora_mcp::{CodeSearch, MemoryAudit, ServerBuilder, serve_stdio};

fn serve(repository: std::path::PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let core = ServerBuilder::new(Arc::new(MemoryAudit::default()))
        .add_tool(Box::new(CodeSearch(repository)))?
        .build();
    serve_stdio(&core, std::io::stdin(), std::io::stdout())?;
    Ok(())
}
```

## Not built

TLS and `https`, OAuth, resources and prompts on the server, server-sent notifications, and a check of the protocol revision string against the published specification (**Verify**: `2025-06-18` is used).
