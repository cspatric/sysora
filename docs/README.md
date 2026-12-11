# Sysora documentation

> Sysora is a **proposal** with one part built: the v0.1 observer agent. These documents describe the intended design and constraints, and mark what exists. Wherever a document says "will" or "should", read it as a design intent to be validated. Nothing is released yet.

## Reading order

1. [Vision](vision.md) — what Sysora is for, what it is not, and the research question it must answer.
2. [Architecture](architecture.md) — the components, what exists today, the agent round, and how an incident flows through the design.
3. [Observability](observability.md) — what is collected, how, and at what cost, with the metric catalog of the v0.1 agent.
4. [Observers](observers.md) — how detectors and models plug into the agent, how to add one, and the model pack format.
5. [Models](models.md) — micro-agents, model tiers, the host budget, training and publication.
6. [Third-party models](third-party-models.md) — license review of candidate models and how they may be used.
7. [Security](security.md) — autonomy levels, remediation safety and the threat model.
8. [Distribution](distribution.md) — release channels, packaging and installation safety.
9. [Roadmap](roadmap.md) — milestones, the v0.1 checklist and the criteria for calling each one done.
10. [Architecture Decision Records](adr/README.md) — the decisions behind the design.

## Running the v0.1 agent

These three describe what exists and are checked against the code.

- [Configuration](configuration.md) — every key of `sysora.toml`, the default rules, and how to write your own.
- [CLI](cli.md) — the `sysora` commands, their output and their exit codes.
- [Deployment](deployment.md) — systemd, Docker and Kubernetes, health probes, sizing and the security trade-offs of host mounts.

The [README](../README.md) has the quick start, and [CONTRIBUTING](../CONTRIBUTING.md) explains how to build, test and extend the code.

## Conventions used in these documents

- **Target** — a goal to validate by measurement. Never a guarantee.
- **Illustrative** — an example to explain a concept. Not a final design.
- **Conceptual** — an interface or command that does not exist yet.
- **Verify** — an external fact (license, availability, revision) that must be checked before relying on it.

## Source material

These documents are derived from the original Portuguese specification, [Sysora.md](../Sysora.md). If the two ever disagree, raise it as an issue or an ADR rather than silently picking one.
