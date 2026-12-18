# sysora-provider-contract

Test support for the provider adapters. It is a dependency of tests only: no product crate links it.

The crate has four parts.

| Part | Purpose |
| --- | --- |
| `MockServer` | A hermetic HTTP server on `std::net::TcpListener`, bound to a loopback port. It answers a script of exchanges, checks what the client sent (method, path, headers and a subset of the JSON body), records every request and fails the test when the client sent something that was not expected or did not send something that was. A reply can be a body, chunks with pauses, a stall, an oversized body, garbage or a hangup. |
| `Transcripts` | The wire conversations of one adapter as JSON: what the vendor documents the client sends and what the endpoint answers. The transcripts of this repository are written from the vendors' public documentation and are not recordings of a live service. |
| `suite` | The scenarios every adapter runs through a `Gateway` and checks against the same neutral expectations: a chat, a tool call and its result, streaming text and streaming tool calls, the mapping of HTTP statuses to the error taxonomy, redaction of an error that echoes the key, retries and the audit, replies that are invalid, too large or never finish, an endpoint that is not there, health and discovery, a key that is read again when it is used, and an adversarial check that no secret value reaches any output. |
| `live` | An optional suite that talks to a real endpoint when `SYSORA_LIVE_<ADAPTER>_ENDPOINT` and `SYSORA_LIVE_<ADAPTER>_MODEL` are set, and reports that it was skipped otherwise. |

An adapter implements `Harness`, ships its transcripts and runs every scenario from its own tests with one line, `contract_tests!(Harness)`, which expands to one test per scenario.

```rust
use sysora_provider_contract::{Body, Exchange, Expect, MockServer, Reply};

let server = MockServer::start(vec![Exchange {
    expect: Expect { method: Some("GET".to_owned()), ..Expect::default() },
    reply: Reply { status: 200, headers: Vec::new(), body: Body::Bytes(b"ok".to_vec()) },
}]);
assert!(server.url().starts_with("http://127.0.0.1:"));
```

The mock server handles one connection at a time and closes it after each reply, so it models a single client. It does not implement TLS: the TLS path of the HTTP client is tested separately.
