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

## What you install and what you connect

The install includes every model except one. You install once, the agent works offline on the first start, and the only model-related setup is connecting the large model, the Reasoner ([ADR 0006](adr/0006-ship-small-models-with-the-install.md)).

```mermaid
flowchart TD
  NPM["npm install -g sysora"] --> WRAP["Minimal JS wrapper<br/>(spawn, no shell)"]
  NPM --> BIN["Per-platform Rust binary<br/>agent, CLI, Hub"]
  NPM --> W12["Weights: Tier 1 Nano,<br/>Tier 2 Predictor"]
  NPM --> W3["Weights: Tier 3<br/>Embed, Verifier (Hub)"]

  subgraph BUNDLED["Included in the install: works offline from the first start"]
    T0["Tier 0 statistical detectors<br/>(code in the binary)"]
    T1["Tier 1 Nano micro-agents"]
    T2["Tier 2 Predictor"]
    T3["Tier 3 Embed, Verifier"]
  end

  BIN --> T0
  W12 --> T1
  W12 --> T2
  W3 --> T3

  subgraph CONNECT["You connect: the only model setup"]
    T4["Tier 4 Reasoner<br/>1.5B-4B, 1-3 GB at Q4"]
  end

  CFG["Hub setting:<br/>models.reasoner"] -. "optional" .-> T4
  PULL["sysora models pull reasoner-4b<br/>(explicit, pinned revision, hash check)"] -. "optional" .-> T4
```

Installing the package never downloads heavy models and never installs a privileged service. The small models are files inside the packages, not the result of an install script. Model tiers are explained in [models.md](models.md#model-tiers-what-runs-where).

## First run

This interface does not exist yet:

```bash
npm install -g sysora
sysora init
sysora agent start
sysora doctor
```

The agent starts with tiers 0 to 2 loaded and needs no download and no network. `sysora doctor` reports the loaded models and `reasoner: not configured`. That is enough to observe, detect and predict. Natural-language diagnosis needs the Reasoner.

## Connecting the Reasoner

The Reasoner is optional and is the only model you set up. It is configured **on the Hub**: agents never contact it. Connecting agents to a Hub (enrollment, mTLS) is a separate step, only needed with more than one host.

```mermaid
flowchart TD
  Q{"Do you want natural-language<br/>diagnosis?"}
  Q -- no --> N["Leave the Reasoner disabled.<br/>Everything else keeps working."]
  Q -- yes --> W{"Where will the model run?"}
  W -- "On the Hub host" --> L["Pull reasoner-4b;<br/>the Hub serves it"]
  W -- "On a server you run" --> E["Set the endpoint<br/>(OpenAI-compatible)"]
  W -- "At a third-party provider" --> X["Set the endpoint and opt in<br/>to sending redacted evidence"]
```

| Option | What you do | Where incident evidence goes |
|---|---|---|
| **Not configured** (default) | Nothing. Detection, prediction and rule-based recommendations keep working at autonomy levels L0–L2. | Nowhere |
| **Local model** | `sysora models pull reasoner-4b`. The Hub serves it with llama.cpp. Needs about 2–3 GB of disk for the Q4 weights, and RAM or a GPU sized by measurement. | Stays on your network |
| **An endpoint you run** | Set the endpoint of an OpenAI-compatible server, for example llama.cpp's server. | Stays on your network if the server does |
| **An external API** | Set the endpoint and opt in explicitly. | **Leaves your network.** The evidence is redacted first. Read the provider's terms. |

Illustrative settings. The real schema is not final:

```yaml
models:
  host_budget_mb: 100
  predictor: bundled
  reasoner:
    endpoint: http://localhost:8080/v1
    model: reasoner-4b
    api_key_env: SYSORA_REASONER_KEY
```

`api_key_env` names an environment variable, so the key is not stored in the file. `reasoner: disabled`, the default, keeps the Hub from contacting any model.

## Binaries and npm

- Linux **x86_64** first; **ARM64** later.
- Delivered as optional per-platform packages or signed artifacts.
- The npm `bin` entry points to a minimal JS wrapper that forwards arguments with `spawn` **without a shell** (or an equivalent distribution).
- Before publishing: test `npm pack`, a clean install, and `npm publish --access public`. Prefer CI with OIDC / trusted publishing when configured.
- The npm package name is **unverified**; a scoped name is the fallback.

## Installation safety

- `npm install` must **not** download heavy models or install a privileged service. The small models are files inside the packages, and no install script fetches anything.
- Bundled weights come with a manifest of hashes. The agent verifies them when it loads a model and does not load one that fails the check.
- Anything that is pulled (the Reasoner, optional larger or third-party models) is downloaded **explicitly**, from a **pinned revision**, with hash/signature verification.
- The user authorizes a systemd installation, which uses a dedicated user.
- Offline installation is supported: the small models need nothing beyond the packages, and a pulled model can be installed from a cache. Uninstall is clear.

## Model weight sizes (estimates)

Weights only. Real RAM depends on context length and runtime.

| Model | Approx. size | In the install? |
|---|---|---|
| Nano micro-agents (ONNX) | 10–100 KB INT8, 40–400 KB FP32, each | Yes |
| Predictor (ONNX) | About 1 MB INT8 or 4 MB FP32 at ~1M parameters | Yes |
| Embed, Verifier (Hub) | Tens of MB at most | Yes, with the Hub |
| Reasoner 1.5B Q4 | ~1 GB | No |
| Reasoner 3B Q4 | ~2 GB | No |
| Reasoner 4B Q4 | ~2–3 GB | No |
| Reasoner 7B Q4 | ~4–5 GB | No |

The Hub is sized by measurement, not by these estimates.

## SDK and integrations

- The npm SDK lets applications subscribe to predictions and incidents through APIs over a Unix socket or gRPC. It **does not replicate models** in each process.
- Webhooks, Slack, Teams and email are optional and require authentication, retries and redaction.
- The Console shows evidence, risks, the action taken, before/after, and history.
