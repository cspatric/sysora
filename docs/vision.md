# Vision

## Purpose

Create an open-source, local-first, cloud-independent platform that turns Linux servers into a network of distributed intelligence. Sysora should:

1. Observe hosts continuously and cheaply.
2. Predict failures before they happen.
3. Diagnose probable root causes with verifiable evidence.
4. Propose, and — only where explicitly authorized — execute remediations.
5. Verify that a remediation worked, and roll back or escalate if it did not.
6. Communicate incidents clearly to the people responsible.
7. Connect infrastructure signals to source code, without ever modifying production arbitrarily.

The project should also demonstrate systems engineering, applied ML, model training, big-data handling, local inference, security, distributed systems and reproducible research. It must not be just a wrapper around an LLM.

## Principles

### Language and stack
- **Rust** for the daemon, CLI, runtime, collection, processing, gateway, orchestration and security.
- **Python** only for data preparation, training, evaluation and model export.
- A minimal **JS/TS** layer is acceptable for the npm SDK.

### Integration
- OpenTelemetry is an **optional** integration, never a prerequisite. Installation must produce value without instrumenting applications.

### Models
- No LLM is required on every host. Supported shapes are: one shared central model (for example a quantized ~4B model), a self-hosted endpoint, an optional external API, or no LLM at all.

### Footprint
- The local agent must be light enough for an Ubuntu host with 4 GB of RAM.
- Applications must never depend on the agent to run.

### Privacy
- No external data upload by default.
- Models and code are distributed publicly according to their licenses. Monetization is not a goal.

### Safety
- Progressive autonomy, typed actions, least privilege, auditing, and human approval for high-risk actions. See [security.md](security.md).

## Non-goals

- Implementing the whole roadmap at once.
- Claiming that a small model can resolve every incident. Abstention and escalation are first-class outcomes.
- Full visibility into business logic without instrumentation or integration. That is not possible; Sysora is explicit about the limits of what it can observe.
- Injecting faults into production. Fault injection happens only in the isolated lab.
- Pretraining a foundation model from scratch. The Reasoner is a derivative of an existing licensed model and must never be described otherwise.
- Requiring Kafka, Flink or any heavy data platform for the MVP.

## Central research question

> Can compact, specialized local models, combined with adaptive observability and on-demand central reasoning, predict and diagnose incidents at lower cost and with less operational impact than agents based exclusively on LLMs — while preserving safety and effectiveness?

This must be **demonstrated, not presumed.** That implies baselines (rules, statistics), ablations, fixed seeds, temporal and per-host splits, confidence intervals, and publishing negative results. See [models.md](models.md) and the benchmarking section of [roadmap.md](roadmap.md).

## Honest limits

- All numeric figures in these docs (RSS, CPU, overhead, parameter counts, token rates) are experimental targets.
- Synthetic faults from the lab do not, on their own, justify claims of generalization to production.
- Millions of events are not millions of independent incidents.
- A compact LLM may be insufficient for complex bugs; escalation to a larger configured model, or abstention, must be supported.
