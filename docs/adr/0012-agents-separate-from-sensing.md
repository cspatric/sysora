# 0012. Agents are separate from sensing and evaluation

- **Status:** Proposed
- **Date:** 2026-12-11
- **Deciders:** Project owner

## Context

[ADR 0010](0010-principles-for-autonomous-operation.md) reserves the word agent for components with goals, beliefs, shared memory, a decision policy, bounded actions and a budget. [ADR 0007](0007-models-and-detectors-as-observers.md) made models and statistical detectors observers: they read a window of series and emit findings. That decision stands. An observer evaluates what the collectors already gathered, and it cannot decide to look at anything else.

The direction asks for components that can. When an incident opens, something has to decide which process to inspect, which cgroup file to read and whether a probe is worth its cost, using only what the host exposes and without a mapping from application names to diagnoses. That is a different job from evaluating a series, with different inputs, outputs and failure modes.

## Decision

We will add a cognitive layer as new crates and leave the existing layers as they are.

1. **Boundaries.** Collectors and event sources produce observations. Evaluators and models turn observations into findings. Agents consume findings, the entity graph and uncertainty, and they act only through typed tools. Collectors and evaluators never call agents. Agents never read an operating system interface directly.
2. **Tools are the only actions.** A tool has typed inputs, typed outputs, declared capabilities, a cost model, a risk class and a timeout. Its arguments are entity identifiers validated against the graph, not paths or command lines. The first tool set is read-only.
3. **Shared memory is a blackboard.** Observations, beliefs, hypotheses, evidence and tool results are typed facts with provenance and a time to live, held within a fixed budget.
4. **A policy is pluggable.** An agent decides through a policy trait that returns one of: act with a tool, conclude, wait, escalate. The first policies are hand-written and generic. They choose by expected information gain per cost. A learned policy competes against them in the experiments and ships only if it wins.
5. **Cooperative scheduling inside the budget.** Agents run on the governor's budget, without an async runtime, and at most a small fixed number of investigations run at once.
6. **Outcomes include "undetermined".** A conclusion carries its evidence, its uncertainty and what remained unknown. Failing to resolve a case is a valid result, and it triggers escalation.

## Alternatives considered

- **Extend the `Observer` trait with actions.** Rejected. It mixes evaluation, which is cheap, pure and bounded, with action, which is costly and can perturb the host. The observer contract and its tests stay simple.
- **An asynchronous runtime for agents.** Rejected for the footprint it adds on a 2 GB host. Investigations are short and bounded, so cooperative scheduling is enough. Revisit if measurement shows otherwise.
- **A language model as the agent loop.** Rejected as the default, for the reasons in ADR 0010. The Reasoner receives a case file when the local loop cannot conclude.

## Consequences

- **Positive:** the property that matters, the ability to choose evidence by value and cost, lives in one place and is measured against explicit baselines. The sensing and evaluation code keeps its present shape.
- **Negative:** a new layer means new surface to secure and to keep within budget. A bad policy can waste the budget or probe a host that is already in trouble, so the governor must be able to stop every agent.
- **Follow-ups:** the layer depends on the entity graph, the tool set and the feature interface, which are milestones M6, M7 and M9 in the [roadmap](../roadmap.md). Experiments E8 to E10 in the [research plan](../research-plan.md) decide whether the layer ships on by default. A separate ADR must define the tool sandbox, with Landlock and seccomp as candidates, before any tool above the lowest risk class exists.
