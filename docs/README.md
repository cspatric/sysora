# Sysora documentation

> Sysora is a **proposal** with a built core: the v0.1 observer agent, and the host, Hub, provider, harness, code and Lab work that the roadmap marks as built, with its limits. These documents describe the design and constraints, and mark what exists and what was verified. Wherever a document says "will" or "should", read it as a design intent to be validated. Only the default observer agent is published, as pre-releases on GitHub, `ghcr.io` and npm. The capabilities behind Cargo features that are off by default are in the source tree and not in the releases.

## Reading order

1. [Vision](vision.md) — what Sysora is for, what it is not, and the research question it must answer.
2. [Architecture](architecture.md) — the components, what exists today, the agent round, and how an incident flows through the design.
3. [Observability](observability.md) — what is collected, how, and at what cost, with the metric catalog of the v0.1 agent.
4. [Observers](observers.md) — how detectors and models plug into the agent, how to add one, and the model pack format.
5. [Models](models.md) — micro-agents, model tiers, the host budget, training and publication.
6. [Third-party models](third-party-models.md) — license review of candidate models and how they may be used.
7. [Security](security.md) — autonomy levels, remediation safety and the threat model.
8. [Distribution](distribution.md) — release channels, packaging and installation safety.
9. [Roadmap](roadmap.md) — two tracks of milestones, the v0.1 checklist and the criteria for calling each one done.
10. [Architecture Decision Records](adr/README.md) — the decisions behind the design.

## The autonomy and agent runtime proposals

Proposals that wait for approval. They take the project from an observer to a system that investigates unknown environments, reasons with language models, proposes code changes and, only when authorized, acts. Read them in this order.

1. [Gap analysis](gap-analysis.md) — what v0.1 has and lacks against the new direction, with evidence, priorities and a metric correctness audit.
2. [Autonomy architecture](autonomy.md) — perception, representation, cognition and agency on the host, with the invariants that bind them.
3. [Budgets](budgets.md) — the resource envelope and how it is divided and enforced.
4. [Agent runtime](agent-runtime.md) — model providers, the harness, the tool engine, the Coder, MCP and the training data.
5. [Modules](modules.md) — the crate map, the layers and the rules that keep the host agent small.
6. [Threat model](threat-model.md) — assets, adversaries, threats, security requirements and the tests that check them.
7. [Research plan](research-plan.md) — the benchmark, the baselines and the experiments that decide what ships.
8. [Related work](related-work.md) — what comparable projects do, and what Sysora has to prove.
9. [Naming](naming.md) — availability of the name, and what else carries it.

## Running the v0.1 agent

These describe what exists and are checked against the code.

- [Configuration](configuration.md) — every key of `sysora.toml`, the default rules, and how to write your own.
- [CLI](cli.md) — the `sysora` commands, their output and their exit codes.
- [Recording and replay](recording.md) — the recorder, the trace format and `sysora replay`, with what they cost and what they do not cover.
- [Evaluating a detector](evaluation.md) — how `sysora-ml evaluate` scores alerts against a fault timeline, and what it never shows as a number.
- [Training a model](training.md) — how `sysora-ml train` turns recorded runs into a model pack and a report, and what the report cannot show.
- [Plan: training the first host models](model-training-plan.md) — the Lab campaign at 10 seconds and the bar a model had to pass, carried out with the departures it lists.
- [The `sysora-trained` card](../models/sysora-trained/README.md) — the data, the results and the limits of the pack that ships.
- [Investigation](investigation.md) — the entity graph, the typed probes and the bounded investigation of an open incident, and what the E9 experiment showed.
- [Features](features.md) — the versioned feature specification that the Rust runtime and the Python training share.
- [Datasets](datasets.md) and [Language model training](lm-training.md) — data cards, trajectories and gates, and the entry points to train a language model, with what was never run.
- [The Lab and the Bench](bench.md) — the fault catalog, the baselines, the metrics and the first campaign.
- [The Hub](hub.md) — the protocol, enrollment, the store and the read API, behind the `hub` and `uplink` features.
- [The Console](console.md) — the read-only web view of one tenant, its limits, its security controls and its measurements, and the SDKs it reads through.
- [Sandbox, code and MCP tooling](sandbox.md) — the isolation tiers and the escape tests, with the code and MCP crates.
- [Deployment](deployment.md) — systemd, Docker and Kubernetes, health probes, sizing and the security trade-offs of host mounts.
- [Releasing](releasing.md) — how a version goes from `main` to GitHub, `ghcr.io` and npm, and what cannot be undone.

The [README](../README.md) has the quick start, and [CONTRIBUTING](../CONTRIBUTING.md) explains how to build, test and extend the code.

## Conventions used in these documents

- **Target** — a goal to validate by measurement. Never a guarantee.
- **Illustrative** — an example to explain a concept. Not a final design.
- **Conceptual** — an interface or command that does not exist yet.
- **Verify** — an external fact (license, availability, revision) that must be checked before relying on it.

## Source material

These documents are derived from the original Portuguese specification, [Sysora.md](../Sysora.md). If the two ever disagree, raise it as an issue or an ADR rather than silently picking one.
