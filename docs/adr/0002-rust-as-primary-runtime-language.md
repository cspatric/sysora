# 0002. Rust for the runtime, Python for AI and models

- **Status:** Accepted
- **Date:** 2026-12-11
- **Deciders:** Project owner

## Context

The Sysora agent runs on production Linux hosts, including machines with 4 GB of RAM, alongside applications that must never depend on it. It must have a small, predictable footprint, no garbage-collection pauses on the hot path, strong memory safety (it parses untrusted logs and handles network input), and good support for eBPF, async I/O and gRPC. Targets to validate: the agent without optional host-side models ≤ 100 MB RSS (host-side models have their own 100 MB budget, see [ADR 0004](0004-host-model-memory-budget.md)) and ≤ 1% of one core on average.

Model training, by contrast, depends on the Python ML ecosystem (PyTorch, Transformers, PEFT).

The project owner confirmed the split on 2026-12-11: Python for AI and models, Rust for everything else.

## Decision

- **Python** is used for everything related to AI and models: data preparation, training, fine-tuning, evaluation, quantization and export of model artifacts (ONNX for the small models, GGUF for the Reasoner).
- **Rust** is used for everything else: the daemon, CLI, runtime, collection, processing, gateway, orchestration, policy engine, executor and security components.
- **No Python runs on monitored hosts.** Rust consumes exported artifacts; Python never sits in the runtime path.
- The only non-Rust code allowed at the edges is minimal glue that an ecosystem requires, such as the JavaScript launcher an npm package needs. Any other exception requires a new ADR.

## Alternatives considered

- **Go** — fast to write and good for networking, but a garbage-collected runtime makes a tight, predictable footprint harder, and the eBPF and inference ecosystems are less aligned with the goals.
- **C/C++** — suitable footprint, but weaker memory-safety guarantees for a component that parses untrusted input.
- **Python for the agent** — rejected: footprint, and the requirement that no Python is loaded on the host.

## Consequences

- **Positive:** small footprint, memory safety, a single static binary per platform, a good fit with Tokio, Aya, tonic and rustls, and the full ML ecosystem for training.
- **Negative:** a steeper contribution barrier; training code and runtime code live in different languages and must agree on model formats (ONNX) and on feature definitions.
- **Open points:**
  - The npm package needs a minimal JavaScript launcher. This is the glue exception above.
  - The Console is served by the Hub and shown in a browser. Whether its front end can avoid hand-written JavaScript (for example with server-rendered pages) is undecided and should be settled when the Console is designed.
  - The footprint targets still have to be validated by the v0.1 overhead tests. If they cannot be met, this ADR is revisited.
- **Follow-ups:** choose the inference runtime (Candle, tract or ONNX Runtime) by measurement in a later ADR, and define the contract between Python exports and the Rust loader (feature schema, shapes, hashes, license metadata).
