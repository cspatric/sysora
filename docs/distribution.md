# Distribution and product

> Proposal. Nothing here is published. Package names are unverified and may change.

## Ecosystem

Sysora Core (daemon), Nano (micro-agents), Predictor, Reasoner/Cortex, Verifier, Hub, Lab, Bench, SDK and Console.

## Channels

| Channel | Content |
|---|---|
| GitHub | Source code and releases, in one monorepo ([ADR 0005](adr/0005-single-monorepo-under-apache-2-0.md)) |
| crates.io | Rust crates |
| npm | CLI and SDK, plus per-platform binaries |
| Hugging Face | Model weights, adapters and datasets |
| Docker Hub / other registry | Hub and Lab images |
| Project site | Documentation, installation, architecture, model cards, benchmarks, security guides |

## License

**Apache-2.0** for Sysora's own code and documentation, with the standard text in [LICENSE](../LICENSE) ([ADR 0005](adr/0005-single-monorepo-under-apache-2-0.md)). Dependency, model and dataset licenses are separate: they are reviewed on their own and must be preserved and attributed. Weights that Sysora trains from scratch are intended to be Apache-2.0 as well, a derivative of a third-party model keeps the upstream terms ([third-party-models.md](third-party-models.md)), and dataset licenses are not decided yet.

## Conceptual CLI

This interface does not exist yet:

```bash
npm install -g sysora
sysora init
sysora agent start
sysora status
sysora predict
sysora diagnose
sysora incidents
sysora models pull predictor
sysora models pull reasoner-4b
sysora hub start
sysora doctor
sysora stop
```

## Binaries and npm

- Linux **x86_64** first; **ARM64** later.
- Delivered as optional per-platform packages or signed artifacts.
- The npm `bin` entry points to a minimal JS wrapper that forwards arguments with `spawn` **without a shell** (or an equivalent distribution).
- Before publishing: test `npm pack`, a clean install, and `npm publish --access public`. Prefer CI with OIDC / trusted publishing when configured.
- The npm package name is **unverified**; a scoped name is the fallback.

## Installation safety

- `npm install` must **not** download heavy models or install a privileged service.
- Models are downloaded **explicitly**, from a **pinned revision**, with hash/signature verification.
- The user authorizes a systemd installation, which uses a dedicated user.
- Offline installation with a cache is supported; uninstall is clear.

## What ships where

```mermaid
flowchart TD
  NPM["npm install -g sysora"] --> WRAP["Minimal JS wrapper<br/>(spawn, no shell)"]
  NPM --> BIN["Per-platform Rust binary<br/>agent, CLI, Hub"]
  BIN --> T0["Tier 0 statistical detectors<br/>(inside the binary)"]
  BIN -. "proposal, to be settled in an ADR" .-> T1["Tier 1 Nano models<br/>(small ONNX, bundled)"]

  PULL["sysora models pull ..."] --> REV["Pinned revision"]
  REV --> HASH["Hash / signature check"]
  HASH --> CACHE[("Local model cache")]
  CACHE --> T2["Tier 2 Predictor"]
  CACHE --> T3["Tier 3 Embed, Verifier (Hub)"]
  CACHE --> T4["Tier 4 Reasoner (Hub)"]
```

Installing the package never downloads heavy models and never installs a privileged service. Model tiers are explained in [models.md](models.md#model-tiers-what-runs-where).

## Model weight sizes (estimates)

Weights only. Real RAM depends on context length and runtime.

| Model | Approx. size |
|---|---|
| Nano / Predictor (ONNX) | small (KB–MB range, depends on architecture) |
| Reasoner 1.5B Q4 | ~1 GB |
| Reasoner 3B Q4 | ~2 GB |
| Reasoner 4B Q4 | ~2–3 GB |
| Reasoner 7B Q4 | ~4–5 GB |

The Hub is sized by measurement, not by these estimates.

## SDK and integrations

- The npm SDK lets applications subscribe to predictions and incidents through APIs over a Unix socket or gRPC. It **does not replicate models** in each process.
- Webhooks, Slack, Teams and email are optional and require authentication, retries and redaction.
- The Console shows evidence, risks, the action taken, before/after, and history.
