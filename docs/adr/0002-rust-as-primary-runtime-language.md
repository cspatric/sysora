# 0002. Rust as the primary runtime language

- **Status:** Proposed
- **Date:** 2026-12-11
- **Deciders:** Project maintainers

## Context

The Sysora agent runs on production Linux hosts, including machines with 4 GB of RAM, alongside applications that must never depend on it. It must have a small, predictable footprint, no garbage-collection pauses on the hot path, strong memory safety (it parses untrusted logs and handles network input), and good support for eBPF, async I/O and gRPC. Targets to validate: the agent without optional host-side models ≤ 100 MB RSS (host-side models have their own 100 MB budget, see [ADR 0004](0004-host-model-memory-budget.md)) and ≤ 1% of one core on average.

Model training, by contrast, depends on the Python ML ecosystem (PyTorch, Transformers, PEFT).

## Decision

We will use **Rust** for the daemon, CLI, runtime, collection, processing, gateway, orchestration and security components. We will use **Python** only for data preparation, training, evaluation and model export. The npm SDK may contain a minimal JS/TS layer. No Python runs on monitored hosts.

## Alternatives considered

- **Go** — fast to write and good for networking, but a garbage-collected runtime makes a tight, predictable footprint harder, and eBPF/ML inference ecosystems are less aligned with the goals.
- **C/C++** — suitable footprint, but weaker memory-safety guarantees for a component that parses untrusted input.
- **Python for the agent** — rejected: footprint and the requirement that no Python is loaded on the host.

## Consequences

- **Positive:** small footprint, memory safety, a single static binary per platform, good fit with Tokio, Aya, tonic and rustls.
- **Negative:** steeper contribution barrier; ML training code and runtime code live in different languages and must agree on model formats (ONNX).
- **Follow-ups:** validate the footprint targets with real benchmarks (v0.1), and choose the inference runtime (Candle, tract or ONNX Runtime) by measurement in a later ADR. This ADR moves to `Accepted` once the v0.1 overhead tests support it.
