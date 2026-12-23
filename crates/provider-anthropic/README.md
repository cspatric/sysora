# sysora-provider-anthropic

The adapter for the Anthropic Messages API. It implements `sysora_provider::Provider` on top of `sysora-provider-http`.

```rust
use sysora_provider::Provider;
use sysora_provider_anthropic::{AnthropicConfig, AnthropicProvider};
use sysora_secret::{Resolver, SecretRef};

let key = SecretRef::parse("env:ANTHROPIC_API_KEY").unwrap();
let provider = AnthropicProvider::new(AnthropicConfig::new(key), Resolver::from_process()).unwrap();
assert_eq!(provider.kind(), "anthropic");
assert!(provider.can_stream());
```

## What it sends and reads

| Operation | Request | What is read |
| --- | --- | --- |
| Chat | `POST {endpoint}/v1/messages` | The text blocks and the `tool_use` blocks, the stop reason and the token usage. Blocks of any other kind, such as thinking, are skipped. |
| Stream | The same with `stream` on | Server sent events: text deltas, `input_json_delta` fragments of a tool input, the stop reason, the counts of both ends of the message and the `message_stop` event. A stream that ends without a stop reason or `message_stop` is an invalid reply, and an `error` event is mapped to the error taxonomy. |
| Health | `GET {endpoint}/v1/models/{model}` | Whether the model exists: a 404 means it does not. |
| Discovery | The same request | `max_input_tokens` as the context window and `max_tokens` as the output limit, when the reply carries them. Nothing else is discovered. |

The key is sent as `x-api-key` together with `anthropic-version`, which defaults to `2023-06-01` and is validated as a version string. The system messages of the neutral request become the `system` field, the results of tool calls go into one user message ahead of any text, and an empty text block is dropped because the API refuses it.

The API requires a limit on output tokens, and a request without one is refused instead of getting a number that nobody chose. The API has no JSON mode, so a request for a JSON object or a JSON schema is refused as unsupported.

## Credentials

The key is required. It is a reference that is resolved at the moment of each call, so a rotated key is used by the next request, and it is written into the header by `sysora-provider-http` only. It is refused over a clear text connection to any host that is not this machine.

## What it does not do

- It does not send images or documents, use prompt caching, extended thinking, citations or the batch API.
- It does not follow redirects, use a proxy or accept a private certificate authority.
- It reads the model limits from the model record when they are there and does not guess them when they are not, so the operator declares the context window.

The transcripts of the tests are written from the public Anthropic API reference. They are not recordings of a live service, and the fields of the model record that discovery reads are **Verify** against the live API. A live suite is available behind `SYSORA_LIVE_ANTHROPIC_ENDPOINT` and `SYSORA_LIVE_ANTHROPIC_MODEL` and is skipped when they are not set.
