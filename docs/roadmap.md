# Roadmap

> Proposal. Milestones are ordered by dependency, not by date. v0.1 is in progress, and no milestone is complete until its delivery criteria are met with **real tests and benchmarks**. The model pack format, planned for v0.2, was built early so that models plug into the agent as observers. Nothing else from v0.2 onward has been started.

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

Status of the delivery criteria above, and of what was added while building them:

- [x] Rust agent that reads procfs, sysfs and cgroup v2 with 13 collectors.
- [ ] journald collection.
- [x] Normalized collection into a bounded series store, a ring buffer of 360 points per series by default.
- [x] The `sysora` command line: `run`, `snapshot`, `status`, `health`, `doctor`, `config`, `models` and `version`.
- [x] Agent health: a status file, the agent's own vitals as series, and `sysora health` as a container probe.
- [ ] Overhead tests. A first smoke measurement exists ([Observability](observability.md#first-measurement)), and `make footprint` repeats it. The benchmark on a 4 GB host with a workload, with and without the agent, has not been run, so the targets in [Observability](observability.md#initial-targets-to-validate-not-guarantees) are still unvalidated.
- [x] No LLM and no write actions. The agent only reads.
- [x] Detectors on the host: threshold, forecast, anomaly and shift, with 47 default rules, hysteresis, and incidents grouped by domain.
- [ ] A memory and disk detector compared against a baseline, as the guiding rule asks. The detectors exist and are unit tested, and no comparison has been made.
- [x] Records as JSON lines on stdout and in a rotating file.
- [x] Strict TOML configuration ([ADR 0009](adr/0009-toml-configuration.md)).
- [x] Offline detection of provider, orchestrator, container runtime and virtualization, and `HostPaths` for observing a node from a pod ([ADR 0008](adr/0008-cloud-native-agent-contract.md)).
- [x] Packaging files: a Dockerfile, a hardened systemd unit and a Kubernetes DaemonSet, and CI with formatting, clippy, tests, docs, the minimum Rust version and cargo-deny.
- [ ] A published release. No tag exists, and the release workflow has not run.
- [ ] The container image and the DaemonSet run on a real cluster.
- [x] Pulled forward from v0.2: the model pack format, the loader with integrity checks and memory budget, and the model observer, tested with synthetic weights ([ADR 0007](adr/0007-models-and-detectors-as-observers.md)). No trained model exists.
- [ ] Configuration reload on SIGHUP. Today the agent reads its configuration at start.

Overhead tests and journald collection are the open delivery criteria. The details of what exists are in [Observability](observability.md#what-the-v01-agent-collects) and in [Deployment](deployment.md).

### v0.2 — Lab and first models
- Initial lab for **memory leak** and **disk** scenarios.
- Labeled dataset.
- Statistical baselines and trained micro-agents. The statistical detectors exist in v0.1. The trained micro-agents do not.
- ONNX export and local benchmark. The v0.1 pack format uses `safetensors` weights and not ONNX ([ADR 0007](adr/0007-models-and-detectors-as-observers.md)), so this item is open.
- Model pack format with a manifest of hashes, and the first trained models packaged into the release ([ADR 0006](adr/0006-ship-small-models-with-the-install.md)). The format exists. The trained models do not.

### v0.3 — Hub and reasoning
- Rust Hub with mTLS.
- On-demand investigation.
- Local LLM or optional API.
- Reasoner connection on the Hub: a local model, an endpoint you run, or an opt-in external API, with a health check.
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
5. Distribution model (binaries, npm wrapper, release signing). Model delivery is decided in [ADR 0006](adr/0006-ship-small-models-with-the-install.md).

| Decision | Status |
|---|---|
| 1. Runtime and language split | Written: [ADR 0002](adr/0002-rust-as-primary-runtime-language.md). |
| 2. Collection strategy | Not written. v0.1 collects from procfs, sysfs and cgroup v2 only. eBPF and journald need their own ADR. |
| 3. Wire protocol | Not written. There is no transport yet. |
| 4. Security model | Not written. The agent has no write actions. [Security](security.md) is a proposal. |
| 5. Distribution model | Partly. Model delivery is in ADR 0006. Binaries and the image are built by the release workflow. The npm wrapper and release signing are not decided. |

Other ADRs written so far, which were not on this list: [0003](adr/0003-self-contained-observability-stack.md) self-contained stack, [0004](adr/0004-host-model-memory-budget.md) host model memory budget, [0005](adr/0005-single-monorepo-under-apache-2-0.md) monorepo and license, [0007](adr/0007-models-and-detectors-as-observers.md) models and detectors as observers, [0008](adr/0008-cloud-native-agent-contract.md) the cloud-native agent contract, and [0009](adr/0009-toml-configuration.md) TOML configuration.

See [adr/](adr/README.md).

## Open questions

- Name availability on registries, domains and trademarks.
- Licenses of model weights and datasets after review. Code and documentation are Apache-2.0 ([ADR 0005](adr/0005-single-monorepo-under-apache-2-0.md)).
- Inference runtime for anything beyond multilayer perceptrons: Candle vs tract vs ONNX Runtime, decided by benchmark. v0.1 runs dense networks with its own forward pass in `sysora-models`.
- Which base model for the Reasoner, decided by evaluation within the available hardware.
- Whether bundled weights are embedded in the binary or shipped as files, and how they are split between a host pack and a Hub pack. In v0.1 a pack is a directory of files that the agent reads at start, and the container image ships it empty.
