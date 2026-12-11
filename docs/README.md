# Sysora documentation

> Sysora is a **proposal**. These documents describe the intended design and constraints, not shipped behavior. Wherever a document says "will" or "should", read it as a design intent to be validated.

## Reading order

1. [Vision](vision.md) — what Sysora is for, what it is not, and the research question it must answer.
2. [Architecture](architecture.md) — the components and how an incident flows through them.
3. [Observability](observability.md) — what is collected, how, and at what cost.
4. [Models](models.md) — micro-agents, model tiers, the host budget, training and publication.
5. [Third-party models](third-party-models.md) — license review of candidate models and how they may be used.
6. [Security](security.md) — autonomy levels, remediation safety and the threat model.
7. [Distribution](distribution.md) — release channels, packaging and installation safety.
8. [Roadmap](roadmap.md) — milestones and the criteria for calling each one done.
9. [Architecture Decision Records](adr/README.md) — the decisions behind the design.

## Conventions used in these documents

- **Target** — a goal to validate by measurement. Never a guarantee.
- **Illustrative** — an example to explain a concept. Not a final design.
- **Conceptual** — an interface or command that does not exist yet.
- **Verify** — an external fact (license, availability, revision) that must be checked before relying on it.

## Source material

These documents are derived from the original Portuguese specification, [Sysora.md](../Sysora.md). If the two ever disagree, raise it as an issue or an ADR rather than silently picking one.
