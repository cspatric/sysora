# 0015. Model providers, data classes and egress control

- **Status:** Proposed
- **Date:** 2026-12-11
- **Deciders:** Project owner

## Context

The Reasoner, the Coder and the Verifier need language models, and the operator should choose them freely: a local server, a cloud API, a private deployment in their own cloud account. Different agents may use different providers. [ADR 0006](0006-ship-small-models-with-the-install.md) already says that the small host models ship with the install and that only the large model is connected by the user.

What the operator sends to a provider matters as much as which one it is. Host evidence and source code contain names, addresses, paths, log lines and sometimes secrets. A fallback that quietly sends them to a more external provider, or a request that carries a secret from a log line, is a data breach that no model quality can justify.

## Decision

We will build providers as adapters behind one neutral abstraction, and enforce data egress in code at the provider boundary.

1. **One neutral trait.** `sysora-provider` defines requests, messages with parts (text, tool call, tool result, opaque provider part), streaming events, usage and a closed error taxonomy. It contains no vendor code. The first adapters are an OpenAI-compatible adapter, which also reaches llama.cpp's server, vLLM and many hosted services, an Ollama adapter, an Anthropic adapter and an AWS Bedrock adapter. An in-process GGUF adapter is optional. Each adapter is a crate, and a composition root wires it in behind a feature.
2. **Capabilities are declared, never assumed.** Each model has a declared context window, output limit, tool calling mode, structured output support, token counting mode, rate limits and price. The values come from the provider's metadata, a table that ships with a release, a small probe, and an operator override. An unknown capability is treated as absent.
3. **Providers have a data class set by the operator.** `local` means the content stays on the operator's machine or network, `private` means a deployment the operator controls in a cloud account, and `external` means a third-party service. The class is configuration and is never discovered.
4. **Content has a sensitivity label.** Content that enters a request carries one of four labels, set by whoever produced it. A tool result carries the label of its source.

   | Label | Examples |
   |---|---|
   | `aggregate` | Numbers, series names, states, entity kinds |
   | `identifying` | Host names, addresses, paths, command lines, image names, user names |
   | `restricted` | Log lines, file contents, source code, patches |
   | `secret` | Anything that matches a secret pattern, and anything a tool marks secret |

5. **The egress gate.** Between the harness and every adapter, a gate checks each part of a request against the highest label that the agent's configuration allows for that provider. A `local` or `private` provider may receive up to `restricted`, after redaction. An `external` provider receives `aggregate` by default, and `identifying` only after pseudonymization with a reversible map that stays on the operator's side. Allowing `restricted` content to an external provider is a per-agent opt-in with a recorded reason. `secret` content is never sent anywhere and is replaced by a placeholder. The gate works on typed parts. It does not parse prompts. Everything it drops, replaces or allows is written to the audit record.
6. **Fallbacks are explicit and cannot weaken the class.** An agent lists its fallbacks with the conditions that allow them. A fallback to a provider with a more external class is refused unless its entry says it is allowed.
7. **Credentials are references.** `env:`, `file:`, `keyring:` and the AWS credential chain. There is no reference that runs a command. Secrets are typed so that they cannot be printed, serialized or logged, and they exist only in `sysora-secret` and in the adapter that needs them.
8. **No provider by default.** With none configured, the deterministic path keeps working: detection, correlation, notification and recommendations from statistics and compact models.
9. **Training use is tagged.** Every trajectory records the model that produced it and the provider's terms. The training pipeline excludes trajectories whose terms forbid training or distillation.

## Alternatives considered

- **Adopt one vendor's SDK as the abstraction.** Rejected. It ties the harness to one vendor's message model and makes the others second class.
- **Require an OpenAI-compatible gateway in front of everything.** Rejected as a requirement. A gateway is a good choice for an operator and it works through the OpenAI-compatible adapter, but native adapters keep features such as Bedrock's signing and the Anthropic message format without a translation layer.
- **Trust the prompt to say what may not be disclosed.** Rejected. The gate is code that acts before the request exists.
- **Detect secrets with a model.** Rejected as the control. Pattern and entropy scanning, plus labels set by the producers, are deterministic and testable, and the residual risk is stated in the [threat model](../threat-model.md#credentials-and-data-egress).

## Consequences

- **Positive:** an operator can mix a local Reasoner with an external Coder and a private Verifier, and the data each of them sees is bounded by configuration they can read. A new vendor is a new crate and nothing else.
- **Negative:** the labels and the gate are plumbing that every tool must respect, and redaction reduces what a model can use. The Reasoner may be less effective on an external provider with `aggregate` content only, and the experiments measure that cost.
- **Risks:** a tool that mislabels its output defeats the gate for that output. Each tool declares a default label and the tests check it. The gate cannot protect what a provider infers from what it legitimately receives.
- **Follow-ups:** an ADR on thin adapters against a multi-provider crate, an ADR on the in-process GGUF engine, and the secret and personal data scanner as part of the security test suite. The configuration surface is described in the [agent runtime](../agent-runtime.md#configuration).
