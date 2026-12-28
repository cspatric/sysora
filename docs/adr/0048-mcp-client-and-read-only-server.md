# 0048. The MCP client with pinned descriptions and a read-only MCP server

- **Status:** Accepted
- **Date:** 2026-12-18
- **Deciders:** Project maintainers

## Context

[agent-runtime.md](../agent-runtime.md#mcp) says that Sysora speaks the Model Context Protocol in both directions. As a client, tools of external servers are untrusted: a server can change a description after it was reviewed, return text that tries to instruct the model, flood the client or hang. As a server, Sysora exposes investigation capabilities to other agents and must not become a way to change anything.

The host agent has a strict configuration and must not link these crates, so the MCP settings cannot go into its file.

## Decision

- **Transports.** Stdio (a child process, started inside the sandbox when the entry says `sandbox = "required"`, with an explicit environment) and streamable HTTP over plain `http`. A small HTTP/1.1 implementation over `std::net` serves both sides. `https` is refused as unsupported. There is no TLS code.
- **Synchronous and bounded.** Threads and blocking I/O. Every message, list, page, description, schema, result, stderr capture and JSON nesting depth has a limit in `McpLimits`, and every request has a timeout. Exceeding a limit is an error.
- **Allowlist and pinning.** Servers come from a strict allowlist. Each tool and resource is fingerprinted with SHA-256 over its name, description and schema. A new item is `not_approved`, a changed one is `changed`, and neither can be called until the operator approves the fingerprint that they reviewed (`sysora mcp approve`). The check and a fresh listing run before every call. Pins are stored as JSON, written atomically.
- **Untrusted output.** Results are returned as `UntrustedContent`: text only, bounded, marked with their source, with the closing marker escaped inside the content. Requests from the server (sampling, roots, elicitation) are declined.
- **Credentials.** A bearer credential is `env:NAME` or `file:/absolute/path` (mode 0600, at most 4 KiB). A literal token in the file is refused. Secrets have a redacting `Debug`.
- **Server is read-only by construction.** `ServerBuilder::add_tool` refuses any tool whose access is `Write`, so there is no flag that turns write tools on. Tools: `incidents.list`, `incidents.case_file`, `probes.list` and `probes.run` (behind a trait with a fixed budget), `code.search` and `code.log`. The CLI serves the incident and code tools. The probe tools exist in the library and are not wired in the CLI.
- **Server controls.** Bearer tokens are stored as SHA-256 and compared in constant time against every entry. Per-client token buckets, a per-client response cap, a connection cap, a loopback-only `Origin`, `POST /mcp` only. A non-loopback bind is refused unless tokens exist and `allow_remote_plaintext` is set. Every handled message, including denials, writes an audit entry with the client, method, tool, SHA-256 of the arguments, outcome and response size. Arguments and tokens are never recorded.
- **Configuration.** A separate strict TOML file, `tooling.toml`, next to the agent configuration (or `--tooling`), parsed by `sysora-mcp`. The agent's own `Config` is unchanged. Pins and the audit log live in the state directory.
- **CLI.** `sysora mcp serve|servers|tools|approve|token`, behind the `mcp` feature.

## Alternatives considered

- **An async runtime and an HTTP crate.** Larger dependency set and binary for a feature that serves a handful of local clients. The synchronous design is simple to bound and to test.
- **Pinning by server only.** A new or changed tool of a known server is exactly the attack, so pins are per tool and per resource.
- **Write tools behind a flag.** A flag can be set by mistake or by configuration injection. The builder refusing them removes the case. A future write surface should be a separate server with its own ADR.
- **Putting `[mcp]` in `sysora.toml`.** The agent rejects unknown keys, and accepting them would make the agent link the crate.

## Consequences

- **Positive:** a hostile server is tested against (an in-repo fixture with oversized, malformed, deep, hanging, noisy, flooding, paging, injecting and description-changing modes), and a changed description cannot be called.
- **Negative:** no TLS, so remote use needs a tunnel or a reverse proxy and `allow_remote_plaintext`, which logs the risk and nothing more. The protocol revision string `2025-06-18` is **Verify**: it was written from memory of the specification and not checked against the published text. Resources and prompts of the server, server-sent notifications and OAuth are not built.
- **Follow-ups:** TLS for the client, the Verify item, wiring the probe tools to the observers, and a fuzzer for the HTTP and JSON-RPC parsers.
