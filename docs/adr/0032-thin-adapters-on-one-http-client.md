# 0032. Thin provider adapters on one blocking HTTP client

- **Status:** Accepted
- **Date:** 2026-12-18
- **Deciders:** project owner

## Context

[ADR 0015](0015-model-providers-data-classes-and-egress.md) left open whether the adapters are thin code over one HTTP client or an adopted multi-provider crate. The adapters must meet limits that the sources of a crate do not promise: bounded bodies and times, no redirects, no proxy, a key that is read only when a request is made and that is removed from every error. The intelligence plane has no async runtime today, and the host agent must not gain one.

## Decision

- **One client crate, `sysora-provider-http`.** It wraps `ureq` 3.6 with `rustls` 0.23 and the `webpki-roots` certificate store. It does not follow redirects, does not read a proxy from the environment, does not pool connections, bounds the size of a request and of a reply, and enforces a timeout on the whole call. A request can carry secrets that are resolved at send time, and every secret it watches is removed from an error text in its plain, JSON-escaped, percent-encoded, base64 and hexadecimal forms.
- **One crate per adapter**, each a few hundred lines that map the neutral types of `sysora-provider` to a vendor format: `openai`, `ollama`, `anthropic`, `bedrock` (Converse API) and `gguf` ([ADR 0033](0033-gguf-through-a-supervised-llama-server.md)). Streaming is implemented for all but Bedrock. When the consumer of a stream asks to stop, the adapter stops reading, drops the connection and returns the `Cancelled` error.
- **Bedrock signs requests itself** with SigV4 over `hmac` and `sha2`, which are the only new cryptographic dependencies. The implementation reproduces the published AWS test vectors for the signature. The AWS SDK was not adopted because of its size and its async runtime.
- **One contract suite.** `sysora-provider-contract` has a mock server and the scenarios that every adapter must pass: a plain answer, a tool call, streamed text and a streamed tool call, a stream that is cut short, the mapping of errors to a closed set, an error that echoes the key, a retried transient failure that is audited, a malformed reply, an oversized reply, a reply that never ends, an unreachable endpoint, health and discovery, a key that is resolved when it is used and the absence of any secret in every output. A new adapter adds one macro call.
- **`ring` as the TLS provider.** `aws-lc-rs` needs `cmake` and a C++ toolchain to build. Only classical key exchange is offered: no post-quantum hybrid. A server that requires one is not reachable.
- **Everything is behind a feature.** The adapters are linked only by `sysora-cli --features intelligence`. The default build is unchanged.

## Alternatives considered

- **An async client (`reqwest`) or a multi-provider crate.** It brings a runtime and a large tree to every binary that enables a provider, and the limits above would have to be proved on code that is not ours. Not chosen.
- **A vendor SDK per adapter.** The same weight, repeated for each vendor, with no common bound on bodies and times.
- **`aws-lc-rs`.** A heavier build and a C++ toolchain requirement for a benefit this project does not need yet.

## Consequences

- **Positive:** one place enforces the limits and the redaction, and a vendor change is a change in one small crate.
- **Negative:** the project owns the wire formats and must keep them current. One `#[allow(deprecated)]` remains, on the function that builds the `ring` crypto provider, because the `rustls` call it uses is marked deprecated in the pinned version.
- **Measured** with `CARGO_BUILD_JOBS=2`, a clean release build of `sysora-cli` on the same machine, while other builds ran:

| Build | Binary size | Clean build time |
| --- | --- | --- |
| Before this change (main at `c7cb8f4`) | 4,506,728 bytes | 122 s |
| Default features after this change | 4,507,320 bytes | 80 s |
| `--features intelligence` | 7,885,008 bytes | 123 s |

  The default binary differs by 592 bytes, which is path and metadata and not code: the dependency closure of the default build, from `cargo tree`, contains no `ureq`, `rustls`, `ring`, `hmac`, `sysora-provider*` or `sysora-secret` crate (99 lines, none of them). The feature adds about 3.4 MB (75%) to the binary and 38 crates to the closure. The build times are not comparable to each other: other builds shared the machine and the cache of dependencies was fresh in each run, so they show only that the feature does not make a clean build much longer. The size was **not** measured on another architecture or after `strip`.
- **Not verified, Verify:** a TLS connection to a real server of any of the vendors, a real Bedrock account, and the streaming of a real Anthropic, OpenAI or Ollama server. The tests use a mock server over plain loopback HTTP. For TLS they check only that an `https` request begins with a TLS handshake record and that a failed handshake is reported.
- **Follow-ups:** a post-quantum key exchange when the TLS provider supports it without a C++ toolchain, and a proxy or private certificate authority if a deployment needs them.
