# Roadmap

> Proposal. Milestones are ordered by dependency, not by date. Nothing here has been started, and no milestone is complete until its delivery criteria are met with **real tests and benchmarks**.

## Guiding rule

Treat the specification as vision and constraints, **not** as an instruction to build everything at once. Start at v0.1 with testable interfaces and explicit resource limits. The first milestone must demonstrate a lightweight observer daemon, followed by a memory and disk detector compared against a baseline. Only then evolve to models and the Hub.

## Milestones

```mermaid
flowchart LR
  V01["v0.1<br/>Observer agent"] --> V02["v0.2<br/>Lab and first models"]
  V02 --> V03["v0.3<br/>Hub and reasoning"]
  V03 --> V04["v0.4<br/>Adaptive observability<br/>and correlation"]
  V04 --> V05["v0.5<br/>Typed remediation"]
  V05 --> V06["v0.6<br/>Source-code integration"]
  V06 --> V07["v0.7<br/>Public Lab, Bench, releases"]
  V07 --> V08["v0.8+<br/>Research"]
```

### v0.1 — Observer agent
- Rust agent reading procfs/sysfs/cgroups and journald.
- CLI, normalized collection, ring buffer, agent health.
- Overhead tests.
- **No LLM and no write actions.**

### v0.2 — Lab and first models
- Initial lab for **memory leak** and **disk** scenarios.
- Labeled dataset.
- Statistical baselines and trained micro-agents.
- ONNX export and local benchmark.

### v0.3 — Hub and reasoning
- Rust Hub with mTLS.
- On-demand investigation.
- Local LLM or optional API.
- QLoRA fine-tuning and comparison against the original model.

### v0.4 — Adaptive observability and correlation
- Adaptive observability states.
- Global correlation.
- Tool schemas.
- Alerts and console/API.

### v0.5 — Typed remediation
- Typed remediation with approval and verification.
- Security tests and tests for central-control failure.

### v0.6 — Source-code integration
- Correlation with commits.
- Sandbox, patch generation, and pull requests with tests.

### v0.7 — Public Lab and releases
- Public Lab and Bench.
- Publication of models and datasets with license, docs and reproducible releases.

### v0.8+ — Research
- Temporal graph models.
- Federated learning with privacy and robustness to poisoning.
- Distillation.
- Experimental World Model.

## Cross-cutting requirements

Apply to every milestone:

- **Record hypotheses, limitations and decisions** (ADRs).
- **Run real tests and benchmarks before declaring results.**
- Use mocks and the isolated lab; never inject faults in production.
- No heavy dependencies and no mandatory paid APIs.
- No privileged commands, service changes, package publishing or external data upload without explicit authorization.

## Initial ADRs to produce

Before or alongside v0.1, record decisions for:

1. Runtime and language split (Rust / Python).
2. Collection strategy (eBPF with procfs/journald fallback).
3. Wire protocol (gRPC/Protobuf with mTLS).
4. Security model (autonomy levels, policy engine, executor).
5. Distribution model (binaries, npm wrapper, model downloads).

See [adr/](adr/README.md).

## Open questions

- Name availability on registries, domains and trademarks.
- Licenses of model weights and datasets after review. Code and documentation are Apache-2.0 ([ADR 0005](adr/0005-single-monorepo-under-apache-2-0.md)).
- Inference runtime: Candle vs tract vs ONNX Runtime, decided by benchmark.
- Which base model for the Reasoner, decided by evaluation within the available hardware.
