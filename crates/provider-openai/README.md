# sysora-provider-openai

The adapter for endpoints that speak the OpenAI chat completions protocol: the OpenAI API itself and the servers that copy it, such as vLLM, LM Studio and the `llama.cpp` server. It implements `sysora_provider::Provider` on top of `sysora-provider-http`.

```rust
use sysora_provider::Provider;
use sysora_provider_openai::{OpenAiConfig, OpenAiProvider};
use sysora_secret::Resolver;

let config = OpenAiConfig::new("http://127.0.0.1:8000/v1");
let provider = OpenAiProvider::new(config, Resolver::from_process()).unwrap();
assert_eq!(provider.kind(), "openai");
assert!(provider.can_stream());
```

## What it sends and reads

| Operation | Request | What is read |
| --- | --- | --- |
| Chat | `POST {endpoint}/chat/completions` | The first choice: text, tool calls (arguments as text or as an object), the finish reason and the token usage. |
| Stream | The same with `stream` and `stream_options.include_usage` | Server sent events: text deltas, tool call fragments, the finish reason, the usage and the `[DONE]` marker. A stream that ends without either one is an invalid reply. |
| Health | `GET {endpoint}/models` | Whether the configured model is listed. An endpoint that answers 404, 405 or 501 is reachable and the answer is "not checked". |
| Discovery | The same request | The `max_model_len` field that vLLM adds to a model entry, as the discovered context window. No other capability can be discovered from this protocol, so everything else stays unknown until the operator declares it. |

A request has tools only when the neutral request has tools, and a response format only when it asks for one. The limit on output tokens goes into `max_tokens`, or into `max_completion_tokens` when `token_field` says so, which the newer OpenAI models need.

## Credentials

The key is optional because local servers need none. It is a reference that is resolved at the moment of each call, so a rotated key is used by the next request, and it is only written into the `Authorization` header by `sysora-provider-http`. The key is refused over a clear text connection to any host that is not this machine.

## What it does not do

- It reads the first choice only and never asks for more than one.
- It does not send images, audio or files.
- It does not follow redirects, use a proxy or accept a private certificate authority.
- It does not detect what a server supports: tool calling, structured output and streaming are capabilities that the operator declares.

The transcripts of the tests are written from the public OpenAI API reference, with `max_model_len` taken from the vLLM documentation. They are not recordings of a live service. A live suite is available behind `SYSORA_LIVE_OPENAI_ENDPOINT` and `SYSORA_LIVE_OPENAI_MODEL` and is skipped when they are not set.
