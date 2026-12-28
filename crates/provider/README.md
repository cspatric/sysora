# sysora-provider

The provider-independent model layer of the Sysora intelligence plane. It defines what a language model sees and answers as typed data, what a model is known to be able to do, and the controls that stand between the operator's data and an endpoint: the egress gate, token budgets, concurrency limits, timeouts, bounded retries with jitter, explicit fallbacks and an audit record. It contains no vendor code and no HTTP client. Each vendor is an adapter crate that implements `Provider`, and only a composition root links an adapter.

```rust
use sysora_provider::{DataClass, Gate, Message, Request, Sensitivity};
use sysora_secret::Redactor;

let gate = Gate::new(DataClass::External, None).unwrap();
let request = Request::new(vec![Message::user("host db-1 is slow", Sensitivity::Identifying)]);
let refusal = gate.clear(&request, "some-model", &Redactor::new()).unwrap_err();
assert!(refusal.to_string().contains("message 0 part 0"));
```

A request that the gate has not cleared cannot reach an adapter, because `Provider::complete` takes a `Cleared`, and only `Gate::clear` can make one.

```rust,compile_fail,E0624
let request = sysora_provider::Request::default();
let _forged = sysora_provider::Cleared::new(&request, "some-model");
```

## What it offers

| Piece | Purpose |
| --- | --- |
| `Message`, `Part`, `ToolCall`, `ToolResult`, `Request`, `Response`, `Usage` | The neutral conversation. Every part carries a sensitivity label set by whoever produced it. Tool calls and results are structured data. A missing usage figure is `None`, never zero. |
| `Provider`, `CallOptions`, `Cancel`, `StreamEvent`, `StreamAssembler` | What an adapter implements: health, discovery, a complete answer and optional streaming. |
| `ModelCapabilities`, `Fact` | Context window, output limit, tool calling, streaming, structured output and vision. Each fact is `Unknown`, `Declared` by the operator or `Discovered` from the endpoint, and an operator declaration wins. An unknown capability is treated as absent. |
| `DataClass`, `Sensitivity`, `Gate`, `Refusal` | The egress gate of ADR 0015. A part above the ceiling of the endpoint, a part labelled `secret` and a part that contains a registered secret value are refused before anything is sent. The refusal says where and why, never what. |
| `Budget`, `SessionMeter`, `estimate_tokens` | A per request input and output budget, a per session budget that concurrent callers cannot overshoot, and a token estimate that is marked as an estimate. |
| `Semaphore`, `RetryPolicy`, `Jitter`, `Clock` | A concurrency limit with a bounded wait, retries with exponential backoff and jitter that honour the `Retry-After` of the endpoint up to a bound, and a clock that tests replace. |
| `FallbackPlan` | An ordered list per role. A fallback that is more external than the primary is refused when the plan is built and again when a request is routed. |
| `AuditLog`, `AuditRecord` | A bounded in memory record of every attempt and every refusal: provider, model, class, label counts, sizes, a digest of the request, usage and latency. It holds no content. |
| `Gateway` | Ties the pieces together for a role: gate, capabilities, budgets, a concurrency permit, the attempt loop with retries, the fallback chain and the audit. |

## Rules the gateway follows

- The gate runs before any network contact, and again on the request as it will be sent. A refusal ends the call and is not a reason to fall back.
- The context window must be known, declared or discovered. A request that does not fit leaves less than 64 tokens for the answer, or exceeds the input budget, is refused locally. Otherwise the output limit is the smallest of the request, the role budget and the model, shrunk to what the window leaves.
- Tool calling and structured output are used only when the capability is known to be present.
- Only unreachable, timed out, rate limited and unavailable endpoints are retried and fall back. A rejected credential, a bad request, an invalid reply and a refusal by the gate are not.
- A stream is never retried after the first event was delivered, because the consumer already holds part of the answer.
- Model output carries the highest label of the request that produced it.
- Error messages from endpoints are untrusted: they are bounded, stripped of control characters and passed through the redactor.

## Limits

- Token counts are estimates (three bytes per token) until the endpoint reports usage, and the audit record says which they are.
- The gate works on the labels that producers set and on registered secret values. It does not scan for secret patterns or pseudonymize identifying data.
- Cancellation is checked before a send, between retries and between stream events. A request that is already waiting for the endpoint ends at its timeout.
