# 0057. The model bridge discovers capabilities, bounds every call and fails closed

- **Status:** Accepted
- **Date:** 2026-12-22
- **Deciders:** Project owner

## Context

The harness has its own `LanguageModel` trait and no provider crate, and the provider layer ([ADR 0015](0015-model-providers-data-classes-and-egress.md), [ADR 0031](0031-providers-and-credential-references.md)) has gateways with data classes, egress gates, budgets, retries and fallbacks. Providers differ: some have native tool calls, some only constrained JSON output, some neither, and a capability that was not declared or discovered is unknown. A session needs token budgets that come from the provider, a limit on calls in flight, a defined behavior when the provider is down, refuses or cuts a reply, and a promise that nothing is sent when nothing is configured.

## Decision

We will adapt the gateway to the harness in `sysora-reasoner`, not in the harness. Before a session, `discover` asks every target of the role, the provider and its fallbacks, for health and capabilities, and picks one mode that all of them can serve: native tool calls, constrained JSON output, or JSON requested in the prompt. A capability that is unknown is never assumed, so it selects the weaker mode, and the report names the mode that ran. Input and output budgets come from the limits of the provider and the role, replies are cut at 16 KiB and counted, and the number of calls in flight is bounded by the concurrency slots that the gateway keeps for each provider, a call that finds them all busy fails as busy, and the bridge reports that as a rate-limited fault. Cutoffs, refusals, fallbacks and protocol violations are counted. Every provider error is turned into a typed fault, and each fault into an escalation reason: unreachable and timeout, unauthorized, refused, rejected, refused by the egress gate, and a context that does not fit. A role with no provider fails with the instruction to configure one, before anything is sent, and the dry run never contacts a provider. The provider's data class and sensitivity ceiling decide what leaves, and the context is redacted before they are applied.

## Alternatives considered

- **Put the adapter in the harness crate.** The harness would then depend on the provider crates, and so would its other users.
- **Assume native tool calls.** A provider that has none would fail in the middle of a session, with the cost already spent.
- **Change the mode during a session when a call fails.** The session would no longer be reproducible from its log and its report.
- **Stream replies.** It adds a state machine for no check that needs it. It is not built.

## Consequences

- **Positive:** one session works with a local model that can only be asked for JSON and with a hosted one that has tool calls, and the report says which. A provider that is down is an escalation with a reason, never an empty answer.
- **Negative:** one mode for the whole role, so a fallback that is weaker than the primary lowers the mode for the primary too. Discovery probes every target before the session starts, which costs a round trip to each.
- **Follow-ups:** the adapter was tested against a scripted provider and a local HTTP server and was never run against a hosted or a real local model. That needs doing before any claim about how it behaves with one.
