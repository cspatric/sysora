# sysora-provider-ollama

The adapter for the native Ollama API. It talks to `/api/chat`, `/api/tags` and `/api/show` rather than to the OpenAI compatible routes, because only the native API reports what a model can do. It implements `sysora_provider::Provider` on top of `sysora-provider-http`.

```rust
use sysora_provider::Provider;
use sysora_provider_ollama::{OllamaConfig, OllamaProvider};
use sysora_secret::Resolver;

let config = OllamaConfig::new("http://127.0.0.1:11434");
let provider = OllamaProvider::new(config, Resolver::from_process()).unwrap();
assert_eq!(provider.kind(), "ollama");
assert!(provider.can_stream());
```

## What it sends and reads

| Operation | Request | What is read |
| --- | --- | --- |
| Chat | `POST {endpoint}/api/chat` with `stream` off | The message text, its tool calls, `done_reason` and the counts `prompt_eval_count` and `eval_count`. |
| Stream | The same with `stream` on | One JSON object per line: text deltas, tool calls that arrive whole, and a last line with `done`, the reason and the counts. A stream that ends without the last line is an invalid reply. |
| Health | `GET {endpoint}/api/tags` | Whether the configured model is installed, with or without the default `latest` tag. |
| Discovery | `POST {endpoint}/api/show` | The `num_ctx` parameter of the model as the context window, and `tools` and `vision` from the capabilities that newer servers list. A server that does not list capabilities leaves them unknown. |

The Ollama API gives a tool call no identifier, so the adapter makes one that is unique within the process, and a tool result is sent with the name of the call that it answers. The API has no way to force a tool call: a request that requires one is refused as unsupported, and a request that forbids tools is sent without them.

## The context window

Ollama cuts a prompt that is longer than its `num_ctx` setting without saying so, and the default is small. When `num_ctx` is configured, the adapter sends it with every request, so the window that the operator declared is the window that the server uses and a long prompt is not silently shortened. When it is not configured, the model or the server decides, and the context window stays whatever the operator declared or discovery found.

## Credentials

A key is optional, because a local server has none. A key is a reference that is resolved when a request is made and is only written into the `Authorization` header by `sysora-provider-http`, never over clear text to a host that is not this machine.

## What it does not do

- It does not pull, create or delete models.
- It does not send images.
- It does not report the model size or the quantization.

The transcripts of the tests are written from the public Ollama API documentation. The message of the context error is a generic one, because a real Ollama server truncates instead of failing. They are not recordings of a live service. A live suite is available behind `SYSORA_LIVE_OLLAMA_ENDPOINT` and `SYSORA_LIVE_OLLAMA_MODEL` and is skipped when they are not set.
