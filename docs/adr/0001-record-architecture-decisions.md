# 0001. Record architecture decisions

- **Status:** Accepted
- **Date:** 2026-12-11
- **Deciders:** Project maintainers

## Context

Sysora is a large, research-heavy proposal with many open questions: inference runtime, base model, collection strategy, protocol, licensing. The specification explicitly asks to record hypotheses, limitations and decisions, and to avoid declaring results without real tests and benchmarks. Without a durable record, rationale gets lost and the same debates are repeated.

## Decision

We will record each significant architectural decision as an Architecture Decision Record in `docs/adr/`, using the format in [template.md](template.md). ADRs are immutable once accepted; changes are made by superseding them.

## Alternatives considered

- **Decisions only in pull request discussions** — hard to find later and not versioned with the docs.
- **A single long design document** — decisions get edited in place and history is lost.

## Consequences

- **Positive:** rationale is discoverable and reviewable; open questions are explicit.
- **Negative:** small overhead per decision.
- **Follow-ups:** write the initial ADRs listed in the [roadmap](../roadmap.md).
