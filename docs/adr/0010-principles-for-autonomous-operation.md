# 0010. Principles for autonomous operation

- **Status:** Accepted
- **Date:** 2026-12-11
- **Deciders:** Project owner

## Context

The project owner's architectural direction of 2026-12-11 moves Sysora from threshold-based monitoring toward autonomous discovery, investigation and prediction on Linux environments it has never seen. That direction fixes constraints that earlier ADRs left implicit: what counts as an agent, what the agent may assume about a host, what it must say when it does not know, and what it may never do.

Without a binding statement, each of these would be settled one pull request at a time, and the answers would drift. The v0.1 code already follows most of them by accident of scope. It reads only, it has no application knowledge, and it is bounded by a fixed series limit. The direction makes them deliberate before the code grows past the point where they are cheap to keep.

## Decision

We adopt ten principles. They bind every later design and every change to the code. The [autonomy architecture](../autonomy.md#invariants) says how each one is enforced and tested.

1. **Generic perception.** The core reads only Linux kernel interfaces. It has no application names, ports, framework conventions or service-specific parsers. Knowledge about a named application is an optional enrichment that can add labels and relations, and nothing in the core may require it.
2. **Open world.** Absence of evidence is not evidence of absence. A relationship, identity or cause that was not observed is represented as unknown, never as absent and never as assumed.
3. **Provenance.** Every fact records its source interface, time and method. Every claim in a finding traces to recorded evidence.
4. **Explicit data quality.** A value is observed, derived or estimated. A missing value is missing, unsupported, denied, stale or insufficient, and it says why. A collector, metric or model that cannot work is shown as unable to work and is never replaced by a default.
5. **Sensing is not agency.** Collectors and evaluators (thresholds, forecasts, anomaly detectors, models) are not agents. An agent has a goal, beliefs, shared memory, a decision policy, bounded actions and a budget.
6. **Bounded everything.** CPU, memory, disk, network, cardinality, queue depth and time per action each have a budget enforced at the boundary of the component that spends it. When a budget is exceeded the agent degrades in a visible, ordered way and does not fail silently.
7. **Least privilege, read-only by default.** The agent runs unprivileged when it can. Investigative actions are typed tools with declared capabilities, cost and risk. There is no free-form command execution. Remediation is a separate capability behind an independent policy engine and is out of scope until its own ADR.
8. **Local first, language model last.** Compact local components perceive, detect and investigate. The central Reasoner is asked only when local investigation cannot resolve a case within budget, and it receives a structured case file.
9. **No fabricated output.** No metric without a kernel source, no prediction without enough history, and no probability without calibration evidence. An uncalibrated score is labeled as a score.
10. **Python offline only.** Python is for datasets, training, experiments and evaluation. Production agent execution is Rust. OpenTelemetry stays an optional integration, never a dependency ([ADR 0003](0003-self-contained-observability-stack.md)).

## Alternatives considered

- **Ship application-specific knowledge in the core, as a faster path to useful diagnoses.** Rejected. It does not generalize to unknown environments, which is the objective, and it turns a hand-written mapping into a claim of intelligence.
- **Let a central language model investigate from the first signal.** Rejected as the default. It costs latency, money and a network path on every incident, fails offline, and discards the cheap local evidence that could settle most cases. It remains the escalation path.
- **Call every observer an agent.** Rejected. A threshold has no goal and takes no action. Using one word for both hides which components can decide what to look at and which cannot, and that is the property this design depends on.

## Consequences

- **Positive:** the constraints are testable. Each principle maps to a test, a dependency rule or a review check, and a change that breaks one is visible in review.
- **Negative:** the terms of earlier documents change. The trained detectors that [models.md](../models.md) calls micro-agents are models and evaluators, and the word agent is reserved for components that meet principle 5. Some work gets harder: unsupported and insufficient states must be carried through APIs that today return nothing.
- **Follow-ups:** [ADR 0011](0011-explicit-data-quality-and-capability-registry.md) and [ADR 0012](0012-agents-separate-from-sensing.md) propose the mechanisms for principles 4 and 5. [ADR 0007](0007-models-and-detectors-as-observers.md) and [ADR 0004](0004-host-model-memory-budget.md) stay in force. The documents that use the old term are updated when the plan is approved.
