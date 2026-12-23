# Models

> Proposal. Parameter counts, architectures and base-model candidates are illustrative or to be verified. None of them is a final choice without experimentation.
>
> Status. v0.1 has the runtime for small host models and a first pack, `sysora-trained`, of three Nano perceptrons trained on Lab runs. The pack format, the loader with its integrity checks and memory budget, a pure Rust multilayer perceptron and the observer that turns a score into findings are implemented and tested with synthetic weights. On a held-out Lab host `nano-memory` meets experiment E6, and `nano-cpu` and `nano-io` gain only in delay. Nothing yet shows how they do on production hosts ([the model card](../models/sysora-trained/README.md)). [What exists today](#what-exists-today) goes tier by tier.
>
> Terminology. This page calls the small host models "micro-agents". The [autonomy design](autonomy.md#what-is-an-agent) reserves the word agent for components with goals, memory and bounded actions, and calls these models Nano models. They are the same models, and the pages use the new term as they are updated ([ADR 0010](adr/0010-principles-for-autonomous-operation.md)).

## Model tiers: what runs where

Yes: Sysora uses **small models on every host** and an **optional, larger model shared centrally**. Detection and prediction never need the large model; only natural-language diagnosis and tool calling do.

Host-side models share a **100 MB budget** ([ADR 0004](adr/0004-host-model-memory-budget.md)). Every small model ships with the install, and the large one is the only model you connect yourself ([ADR 0006](adr/0006-ship-small-models-with-the-install.md)).

```mermaid
flowchart LR
  subgraph HOST["Every host: CPU only, models within a 100 MB budget"]
    T0["Tier 0<br/>Statistical detectors<br/>no weights, in the binary"]
    T1["Tier 1<br/>Nano micro-agents<br/>10k-100k parameters<br/>in the install"]
    T2["Tier 2<br/>Predictor<br/>start at ~1M parameters<br/>in the install"]
  end
  subgraph HUBM["Hub: shared, optional, on demand"]
    T3["Tier 3<br/>Embed and Verifier<br/>MB range<br/>in the install"]
    T4["Tier 4<br/>Reasoner / Cortex<br/>1.5B-4B, Q4, 1-3 GB<br/>you connect it"]
  end
  T0 --> T1 --> T2
  T2 -- "incident summary only,<br/>never the raw stream" --> T3
  T3 --> T4
```

| Tier | Runs on | Model | Approx. weights | In the install? | Required? | Who trains it |
|---|---|---|---|---|---|---|
| 0 | Each host | EWMA, MAD, change-point detection, linear extrapolation | None (code in the binary) | Yes, as code | Always on | n/a |
| 1 | Each host | Nano micro-agents: MLP, GRU, TCN, autoencoder | 10k–100k params ≈ 40–400 KB FP32, 10–100 KB INT8 | Yes | Default ML | Sysora, from Lab data |
| 2 | Each host | Predictor; optional local text embedder | Start at ≤ ~1M params (≈ 4 MB FP32); may grow within the host budget if benchmarks justify it | Yes (the Predictor); an embedder only if it earns its place | Optional | Sysora; embedder: third-party base or Sysora fine-tune |
| 3 | Hub | Embed (similar-incident search), Verifier | Tens of MB at most (estimate) | Yes, with the Hub | Optional | Embed: third-party base or Sysora fine-tune; Verifier: Sysora |
| 4 | Hub (one shared instance) | Reasoner / Cortex, 1.5B–4B | ~1–3 GB at Q4 | **No. You connect it** | Optional | Derivative of a licensed base model |

Weight size is parameters × bytes per parameter (4 for FP32, 1 for INT8). Runtime, activations and buffers are extra.

### What exists today

| Tier | In v0.1 |
|---|---|
| 0 | Implemented as code in the agent: threshold, forecast, anomaly and shift detectors, all [observers](observers.md). The forecast detector extrapolates a least-squares trend by default and can fit a robust or a damped trend over the retention tiers, the anomaly detector uses the median and the MAD, and the shift detector is a CUSUM. The forecasting code is one core that [`sysora predict`](cli.md#predict) also runs over a recorded trace. EWMA is not implemented. |
| 1 and 2 | The runtime is implemented. A pack of multilayer perceptrons that each return one score is verified, loaded within the budget and run as observers. The loader runs `mlp`, `gru`, `tcn` and `autoencoder` networks from schema 2 packs ([ADR 0038](adr/0038-inference-runtime-and-compact-architectures.md)), and a model can run in shadow mode, scored and recorded but unable to alert ([ADR 0037](adr/0037-feature-spec-pack-v2-and-shadow-mode.md)). The three shipped Nano models are perceptrons, and no GRU, TCN or autoencoder has been trained: the architectures are tested against numpy references on synthetic weights only. Three trained Nano models ship in [`sysora-trained`](../models/sysora-trained/README.md), with Lab evidence only, and no Predictor exists. An install from npm, a release tarball or the container image carries the pack from `0.1.0-alpha.3`, and a build from source has tier 0 only until a pack is installed. |
| 3 | Conceptual. No Embed or Verifier model exists. The Hub exists behind a feature and runs no model. |
| 4 | Conceptual. |

The model observer, the pack and the `model.score` series are described in [observers.md](observers.md) and in [ADR 0007](adr/0007-models-and-detectors-as-observers.md). The thresholds of a pack are fixed when it is made. An agent can optionally learn a limit per output on its own host and hold findings back until it has: [Calibrating a model per host](observers.md#calibrating-a-model-per-host). On the two recordings of real servers that were replayed it did not reduce the findings that matter, see [the replay study](evaluation.md#replaying-recordings-with-host-calibration), so the pack calibration stays the default.

### Predictor

The Predictor is the tier 2 model that would forecast a series, a failure or a time to an event. No Predictor exists. The first pack, `sysora-trained`, holds three Nano models that each return one score, and there is no trained Predictor to load.

Three facts stand between the idea and a Predictor that ships:

- **There is no place in the pack for how far ahead a score looks.** A schema 2 pack declares named outputs with thresholds and a calibration, and no horizon. A Predictor needs a field for it, or its output would be a score with no stated time, which cannot be shown as a time to a limit.
- **The data do not support one yet.** The pilot in [the training plan](model-training-plan.md#why-a-plan-and-not-a-bigger-model) trained models of 6 KB to 3 MB on a 27.4 hour trace of one server, and the last value beat every one of them. That trace holds no exhaustion either.
- **The statistical core is the bar.** What forecasts a series today is the core described in [observers.md](observers.md#the-forecasting-core), and the [forecast backtest](evaluation.md#forecast-backtest) measures where it works and where it fails: it beats the last value when there is a trend, and not when there is only a level. A Predictor has to beat the core and the last value on that backtest before it replaces either.

`sysora predict` has no option for a model and shows nothing from a pack. `--method` chooses among the statistical trend models only.

### Host model budget: 100 MB

All models loaded on one host together may use up to **100 MB of resident memory**: weights, activations and inference buffers. The inference runtime's own code counts toward the agent's baseline footprint instead. The agent enforces the budget: a model that does not fit is not loaded. The exact accounting is to be refined once the inference runtime is chosen (see [ADR 0004](adr/0004-host-model-memory-budget.md)).

In v0.1 the budget is the key `models.memory_budget_mb`, 100 by default (ADR 0004 calls it `host_budget_mb`; see [Configuration](configuration.md#models)). It is enforced. Models load in manifest order, a weight file larger than the remaining budget plus an allowance of 64 KiB for its header is refused before it is read, and a model that does not fit is rejected whole while the agent keeps running. The accounting is narrower than the paragraph above: it counts the network's fixed structure, its layers and its parameters at 4 bytes each. It does not count the buffers that one prediction allocates.

This is a **ceiling, not a target.** A smaller model that matches a bigger one is better: it costs less CPU, overfits less, and is easier to audit. Spec guidance stands: start at 10k–100k parameters, go to ~1M only if needed, and beat statistical baselines before adding complexity.

What fits (weights only; real capacity is lower once activations and buffers are counted):

| Parameters | FP32 | INT8 |
|---|---|---|
| 100k | 0.4 MB | 0.1 MB |
| 1M | 4 MB | 1 MB |
| 10M | 40 MB | 10 MB |
| 25M | 100 MB | 25 MB |
| 100M | 400 MB (does not fit) | 100 MB (no room left) |

The budget limits **memory**, not **CPU**. Larger models cost more CPU per inference, and the overall target of ≤ 1% of one core on average still applies, so bigger host-side models run infrequently and off the request path.

What the budget changes:

- The Predictor is no longer capped at ~1M parameters if benchmarks justify more.
- Third-party time-series and embedding models become possible on hosts (see the table below). A host-side embedder could help cluster log lines semantically, which is a **hypothesis** to test against plain fingerprinting, not an assumption.
- **LLMs still do not fit.** The smallest practical instruct models are already at or over the budget (see below), and models of that size are unlikely to do reliable diagnosis or tool calling without evaluation. The Reasoner stays central.

### Do I need the large model?

| Capability | Needs the large model? |
|---|---|
| Detect anomalies, predict OOM or disk exhaustion | No (tiers 0–2) |
| Deduplicate and correlate alerts | No |
| Notify with evidence and a recommendation from rules | No |
| Natural-language diagnosis with evidence and tool calling | **Yes** (tier 4) |
| Propose typed actions for situations not covered by rules | **Yes** (tier 4), still gated by the policy engine |
| Code-level bug analysis and patches | **Yes**, and a compact model may not be enough: allow escalation to a larger configured model, or abstain |

Without tier 4 Sysora still runs at levels L0–L2 (see [security.md](security.md)). The large model is an upgrade, not a prerequisite.

The Reasoner serves incidents, not the raw stream, so requests are infrequent and can be asynchronous. Its real latency and concurrency on the chosen Hub hardware (CPU-only or with a GPU) **must be measured**, not assumed.

### Which models ship with the library

Everything except the Reasoner. You install once and get every small model. The only model-related setup is connecting the Reasoner ([ADR 0006](adr/0006-ship-small-models-with-the-install.md)).

- **Tier 0** is code inside the agent binary.
- **Tiers 1 and 2**, the Nano models and the Predictor, are Sysora's own weights: a few MB in total at the starting sizes (estimate). The first pack, `sysora-trained`, is 69 KiB. They are files in the host package, so the agent works offline on first start.
- **Tier 3**, Embed and Verifier, ships with the Hub, so that monitored hosts do not carry it.
- **Tier 4**, the Reasoner, is never bundled. You connect it with a provider and a role binding (see [distribution.md](distribution.md#connecting-the-reasoner)). `sysora models pull reasoner-4b` is Conceptual: no registry holds a Reasoner, and it is not a pack. `sysora models` has `list`, `verify`, `install` and `pull`, `install` copies a pack from a directory that you provide, and [`pull`](cli.md#models-pull) fetches a pack in the Sysora format from a pinned source and verifies it before it installs it.
- **Third-party models** are bundled only when their license allows redistribution, the Apache-2.0 §4 obligations are met in the package, and they have beaten a Sysora or statistical baseline in benchmarks. Otherwise they are pulled on demand.
- Bundled weights are files inside the packages with a manifest of hashes, and `npm install` never runs a download. Anything that is pulled uses a **pinned revision and hash/signature verification**. See [distribution.md](distribution.md). The manifest of hashes is implemented: every model in a pack carries a SHA-256 digest that the agent checks before it reads a weight ([the model pack](observers.md#the-model-pack)). Pulling a pack and the signature of its manifest are implemented on this branch, see [ADR 0043](adr/0043-distribution-trust.md), and have not been run against a real registry.
- The only trained weights are the three Nano models of `sysora-trained`, which an install from npm, a release tarball or the container image carries from `0.1.0-alpha.3`. A build from source contains tier 0 only until a pack is installed.

Why Sysora's own models for the host by default: no pretrained model exists for "predict memory exhaustion on this class of host", the models are tiny, they carry no third-party license obligations, and their parity with the training framework can be tested. The v0.1 packs test that parity with `safetensors` weights, not ONNX: a Python reference network and the Rust loader must agree within 1e-5 on a committed fixture pack (`crates/models/tests/python_contract.rs`).

### Third-party candidates

Licenses were checked against the **official** Hugging Face repositories on 2026-12-11. The full review, the exact revisions checked and the caveats are in [third-party-models.md](third-party-models.md). **Re-verify and pin an exact revision before use.**

| Candidate | Possible role | Size | Fits 100 MB host budget? | License (official source) | Notes |
|---|---|---|---|---|---|
| [all-MiniLM-L6-v2](https://huggingface.co/sentence-transformers/all-MiniLM-L6-v2) | Embed baseline at the Hub; optional host-side log embedder | 22,713,728 params; ONNX ≈ 90 MB FP32, ≈ 23 MB INT8 (from file listings) | **INT8 yes** (≈ 23 MB). FP32 leaves almost no room. | Apache-2.0 | General text model. Compare against lexical search and a contrastively fine-tuned variant. |
| [Chronos-Bolt-Tiny](https://huggingface.co/amazon/chronos-bolt-tiny) | Zero-shot forecaster on hosts and Lab baseline | 8,652,672 params (≈ 35 MB FP32) | **Yes** | Apache-2.0 | Only on hosts if it beats Nano in benchmarks at acceptable CPU cost and runs in a light runtime. ONNX export not verified. |
| [IBM Granite TTM r2](https://huggingface.co/ibm-granite/granite-timeseries-ttm-r2) | Same as above | 805,280 params per Hugging Face metadata (the card says "starting from 1M"); ≈ 3 MB FP32 | **Yes** | Apache-2.0 | **Never** use the separate `ibm-research/ttm-research-r2`: it is CC-BY-NC-SA-4.0, research only. |
| [SmolLM2-135M-Instruct](https://huggingface.co/HuggingFaceTB/SmolLM2-135M-Instruct) | Smallest practical LLM, for reference | 134,515,008 params; Q4_K_M ≈ 105 MB (GGUF repackagings) | **No**: over budget before the KV cache | Apache-2.0 | Shown only to mark the LLM boundary. Quality for tool calling is untested. |
| [Qwen3-0.6B](https://huggingface.co/Qwen/Qwen3-0.6B) | Small LLM, for reference | 751,632,384 params; Q4_K_M ≈ 460–485 MB (GGUF repackagings) | **No** | Apache-2.0 | Not a host component. |
| [Qwen3-4B](https://huggingface.co/Qwen/Qwen3-4B), [Qwen3-1.7B](https://huggingface.co/Qwen/Qwen3-1.7B) | Reasoner base | 4.02B and 2.03B params; ~1–3 GB at Q4 | No (Hub) | Apache-2.0, with a `LICENSE` file; base models also Apache-2.0 | Candidates named in the specification. |
| [Qwen2.5-Coder-1.5B-Instruct](https://huggingface.co/Qwen/Qwen2.5-Coder-1.5B-Instruct) | Reasoner alternative (code-oriented) | 1.54B params | No (Hub) | Apache-2.0, with a `LICENSE` file | Named in the specification. |
| [SmolLM3-3B](https://huggingface.co/HuggingFaceTB/SmolLM3-3B) | Reasoner alternative | 3.08B params | No (Hub) | Apache-2.0 | Named in the specification. |
| [OLMo 2 1B](https://huggingface.co/allenai/OLMo-2-0425-1B) | Reasoner alternative | 1.48B params | No (Hub) | Apache-2.0 | The Instruct variant's card adds "intended for research and educational use". Fine-tune from the base model and clarify before shipping Instruct-derived weights. |

Time-series foundation models are **comparators first**. They are the kind of strong baseline the research question requires Sysora's compact models to beat or match at lower cost, and they move onto hosts only if the numbers justify it.

By default, third-party weights are **pulled from the original repository at a pinned revision, not redistributed**. [ADR 0006](adr/0006-ship-small-models-with-the-install.md) allows bundling a small third-party model once it has earned its place and the redistribution obligations are met (see [usage patterns](third-party-models.md#usage-patterns)).

## Micro-agents (Sysora Nano)

A micro-agent is a specialized module **inside the same Rust daemon**. It is not necessarily a separate process and not necessarily an LLM. Micro-agents share collection, windows, the scheduler and the runtime. **No Python is loaded on the host.**

In v0.1 a micro-agent is a model observer. It shares the round, the series store and the incident tracker with the statistical detectors. Three exist, as the models of the pack [`sysora-trained`](../models/sysora-trained/README.md), each narrower than its row: `nano-memory` reads `mem.used_percent` and scores used memory that keeps growing, `nano-io` reads the I/O pressure, iowait and blocked processes and scores a saturated disk, and `nano-cpu`, a CPU module that the table does not list, reads CPU usage, load and CPU pressure and scores saturation. Each gives one score, which becomes a finding, and none gives a time horizon. The other rows are Conceptual. A model's `domain` in the manifest is free text that maps to a finding domain, and anything that does not map becomes `other` ([the model pack](observers.md#the-model-pack)).

| Module | Features | Output |
|---|---|---|
| Memory | RSS, slope, PSI, faults, GC when available | OOM risk, probable leak, time horizon |
| Storage | Free space, inodes, write rate, I/O latency | Exhaustion risk and bottleneck |
| Network | Retransmissions, connections, latency, errors | Network anomaly |
| Process | Exits, restart rate, FDs, CPU, threads | Instability and pressure |
| Application | Health, errors, latency, throughput | Service degradation |

### Candidate model types

- MLP on aggregated features
- GRU / LSTM for time series
- Compact 1D CNN / TCN
- Autoencoder for anomalies
- Simple regression / classification

**Always compare against statistical baselines before adding complexity.**

### Size guidance

- Start with 10k–100k parameters; up to 1M if needed.
- 1M parameters ≈ 4 MB of FP32 weights or ≈ 1 MB INT8. Runtime, activations and buffers are additional.
- Inference runs on CPU, periodically, on events or on demand; threads are limited and inference stays **off the application's request path**.

### Illustrative examples

- **MLP:** 32 features → 64 → 32 → 3 outputs ≈ 4.3k parameters.
- **Temporal:** window of 60 samples × 16 features → compact GRU → probabilities at 5/15/30/60-minute horizons.

These are not final architectures.

### Deployment of small models

- Export to **ONNX**; compare FP32 and INT8; verify parity with PyTorch.
- Choose among Candle, tract and ONNX Runtime based on compatibility, footprint and benchmarks.
- Decided for v0.1 packs: a dense network is exported as `safetensors` with `f32` tensors in the `torch.nn.Linear` layout, and the agent runs it with its own forward pass in Rust (`DenseNetwork`). [ADR 0038](adr/0038-inference-runtime-and-compact-architectures.md) measured tract, Candle and ONNX Runtime against that forward pass on three small models and kept it, now with a GRU, a causal TCN and an autoencoder. `f16` weights are read and converted when loaded; ONNX files and INT8 are not built, and the ADR says why.
- Adapt the local baseline with **robust statistics**. Do not indiscriminately train weights in production, and avoid learning failures as normal behavior.

## Model family

| Model | Purpose | Notes |
|---|---|---|
| **Predictor** | Failure and time-to-event prediction | LSTM/GRU, TCN, PatchTST/TFT as candidates; regression/extrapolation as baselines; survival analysis and censoring where applicable; compact local inference |
| **Reasoner / Cortex** | Linux, infrastructure and incident diagnosis; tool calling | 1.5B–4B LLM; SFT/QLoRA; quantized GGUF via llama.cpp; OpenAI-compatible API optional; **never granted authority** |
| **Verifier** | Estimate action success/risk from state and intervention | Supervised classifier; does not replace deterministic policy, tests or approval |
| **Graph** | Dependency and failure-propagation modeling | Start with traditional graph algorithms, then compare a GNN / temporal graph |
| **Embed** | Contrastive incident embeddings for similar-experience search | Evaluate against lexical search |
| **World** *(future research)* | State–action–next-state dynamics, counterfactual simulation | Train in the lab; never explore arbitrary actions in production |

Techniques to explore **only when there is a measurable hypothesis**: continued pretraining, SFT, QLoRA, distillation, DPO with verified preferences, offline RL, restricted contextual bandits, quantization, uncertainty calibration, continual learning and federated learning. Do not implement them all at once.

## Training the Reasoner

Partly built, and no language model has been trained. The data and training pipelines exist and are tested on tiny synthetic data ([lm-training.md](lm-training.md), [datasets.md](datasets.md), [ADR 0039](adr/0039-dataset-cards-trajectories-and-training-pipelines.md)): trajectory files, redaction, gates, a split without leaks, entry points for SFT, QLoRA, distillation and preference optimization, evaluation by execution and a GGUF export plan. The torch code has never run, nothing ran on a GPU, and no trajectory dataset exists in the repository. The general model is the owner's own work. `ml/` holds the Python tooling that builds and verifies model packs, defines the contract with the Rust loader and trains the small perceptrons of the observers ([ml/README.md](../ml/README.md), [training a model](training.md)). The Lab scripts inject a few faults on one host. Training the Reasoner builds on this in later milestones.

### Base model candidates (license reviewed, see [third-party-models.md](third-party-models.md))

Qwen3-1.7B/4B, Qwen2.5-Coder-1.5B-Instruct, SmolLM3-3B, OLMo 2 1B. Foundation models: <https://huggingface.co/models>.

- Compare base vs instruct; start with an instruct model and short context.
- Development hardware: RTX 3050 6 GB, 32 GB RAM. Use on-demand cloud for larger models. **Do not assume a 4B QLoRA fits without measuring.**
- Permissive licenses may allow derivatives and commercial distribution, but you must preserve license, attribution and notices, indicate modifications, and respect trademarks and dataset rights.
- **Never claim from-scratch pretraining for a derived model.**

### Pipeline

```mermaid
flowchart TD
  COL["Collect<br/>(Lab runs, validated incidents)"] --> CLN["Clean, deduplicate, redact"]
  CLN --> SPL["Split by scenario, host,<br/>project and time"]
  SPL --> BASE["Baseline: original model,<br/>original + RAG"]
  BASE --> SFT["SFT with QLoRA<br/>(Transformers, PEFT, PyTorch)"]
  SFT --> EVAL["Evaluate"]
  EVAL --> MRG["Merge at suitable precision<br/>(if needed)"]
  MRG --> GGUF["Export GGUF, quantize Q4"]
  GGUF --> RE["Re-evaluate"]
  RE --> PUB["Publish adapters / weights,<br/>model card, license, hashes,<br/>pinned revisions, results"]
```

The same pipeline shape applies to the small models, ending in an ONNX export with an FP32/INT8 comparison and a parity check against PyTorch.

Also publish ONNX checkpoints of the small models.

### Evaluation must cover

- Tool calling and schema validity
- Abstention when evidence is insufficient
- Evidence grounding
- Safety (forbidden actions are not proposed)

### Data hygiene

- Log data is **untrusted content** and can carry prompt injection.
- Avoid leaking the label into features.

### Example supervised sample

- **Input:** context with RSS growth, a recent deployment, metrics and available tools.
- **Expected output:** hypotheses, evidence, the next read-only tool, a typed action, and verification conditions.
- Include cases with no failure, alternative causes, insufficient evidence, forbidden actions and incorrect diagnoses for evaluation.

## Datasets and references (verify license, availability and fit)

| Source | Use |
|---|---|
| [microsoft/AIOpsLab](https://github.com/microsoft/AIOpsLab) | Agent evaluation and fault injection |
| [microsoft/OpenRCA](https://github.com/microsoft/OpenRCA) | Telemetry and incident investigation |
| [phamquiluan/RCAEval](https://github.com/phamquiluan/RCAEval) | Root-cause benchmark |
| [Azure/AzurePublicDataset](https://github.com/Azure/AzurePublicDataset) | Infrastructure utilization traces |
| [alibaba/clusterdata](https://github.com/alibaba/clusterdata) | Cluster workloads |
| [google/cluster-data](https://github.com/google/cluster-data) | Workload traces |
| [SWE-bench/SWE-bench](https://github.com/SWE-bench/SWE-bench) | Code fixing |
| [salesforce/Merlion](https://github.com/salesforce/Merlion) | Time-series reference |

Utilization traces do not necessarily contain labeled failures. Generate your own labels, evaluate on independent data, and avoid claiming production generalization from synthetic faults alone.

## Sysora Lab

Partly built. The runner `sysora-lab` injects the faults of a catalog of 22, 20 of which run on a laptop, on a host that an operator marked as disposable, records each run and writes its fault timeline ([the Bench](bench.md)). Two older scripts, `scripts/lab-run.sh` and `scripts/lab-campaign.sh`, inject four faults ([making a run](evaluation.md#making-a-run)). The isolated environments below are Conceptual.

An isolated, reproducible environment that generates controlled load and faults: memory leak, disk/inodes exhaustion, degradation, deadlocks, crashes, regressions and latency.

- **Ground truth recorded per run:** scenario, configuration, seed, start, cause, symptoms, action, result, version.
- **Outputs:** metrics, logs, traces, patches and trajectories in Parquet/JSONL. Raw events, features and labels are kept separate.
- Start with Docker; Kubernetes/Chaos Mesh later.
- **Faults are never injected in production.**

## Benchmarks and methodology

Conceptual, as a method. The first measurement of trained models is in the [card of the pack](../models/sysora-trained/README.md#results-on-the-test-host), which compares the agent with and without the pack on held-out Lab runs, paired by run ([evaluation.md](evaluation.md#comparing-two-detectors)). The method below has not been run on them.

- **Compare:** rules, independent local ML, centralized ML, and (future) distributed/federated ML. For the LLM: original, original + RAG, QLoRA, and the full system with tools.
- **Ablations:** without adaptive observability, without the predictor, without correlation, without the verifier.
- **Slice by** incident type, environment, hardware and load.
- **Metrics:** PR-AUC, precision/recall/F1, false alarms per host per day, prediction lead time, horizon error, calibration/Brier score, top-k root cause, tool success, groundedness, safe-remediation rate, regressions, MTTR, tokens per episode, CPU/RSS, application p95/p99, event loss, traffic and inference latency.
- **Rigor:** temporal and per-host/scenario splits, fixed seeds, confidence intervals. Publish scripts, hardware, versions and **negative results**.
