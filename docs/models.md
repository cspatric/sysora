# Models

> Proposal. Parameter counts, architectures and base-model candidates are illustrative or to be verified. None of them is a final choice without experimentation.

## Model tiers: what runs where

Yes: Sysora uses **small models on every host** and an **optional, larger model shared centrally**. Detection and prediction never need the large model; only natural-language diagnosis and tool calling do.

```mermaid
flowchart LR
  subgraph HOST["Every host: CPU only, KB to MB"]
    T0["Tier 0<br/>Statistical detectors<br/>no weights"]
    T1["Tier 1<br/>Nano micro-agents<br/>10k-100k parameters"]
    T2["Tier 2<br/>Predictor<br/>up to ~1M parameters"]
  end
  subgraph HUBM["Hub: shared, optional, on demand"]
    T3["Tier 3<br/>Embed and Verifier<br/>MB range"]
    T4["Tier 4<br/>Reasoner / Cortex<br/>1.5B-4B, Q4, 1-3 GB"]
  end
  T0 --> T1 --> T2
  T2 -- "incident summary only,<br/>never the raw stream" --> T3
  T3 --> T4
```

| Tier | Runs on | Model | Approx. weights | Required? | Who trains it |
|---|---|---|---|---|---|
| 0 | Each host | EWMA, MAD, change-point detection, linear extrapolation | None (code in the binary) | Always on | n/a |
| 1 | Each host | Nano micro-agents: MLP, GRU, TCN, autoencoder | 10k–100k params ≈ 40–400 KB FP32, 10–100 KB INT8 | Default ML | Sysora, from Lab data |
| 2 | Each host, opt-in | Predictor | Up to ~1M params ≈ 4 MB FP32, 1 MB INT8 | Optional | Sysora |
| 3 | Hub | Embed (similar-incident search), Verifier | Tens of MB at most (estimate) | Optional | Embed: third-party base or Sysora fine-tune; Verifier: Sysora |
| 4 | Hub (one shared instance) | Reasoner / Cortex, 1.5B–4B | ~1–3 GB at Q4 | Optional | Derivative of a licensed base model |

Weight size is parameters × bytes per parameter (4 for FP32, 1 for INT8). Runtime, activations and buffers are extra.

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

Recommendation: ship only models Sysora trains itself, and pull anything third-party only on the Hub.

- **Tier 0** is code inside the agent binary.
- **Tier 1 Nano models** are the natural candidates to bundle: a few hundred KB each at most, so the agent can work offline on first start. Whether to bundle or pull them is a proposal to settle in the distribution ADR.
- **Tier 2 Predictor** is pulled explicitly: `sysora models pull predictor`.
- **Tiers 3 and 4** are pulled explicitly on the Hub only: `sysora models pull reasoner-4b`.
- Everything pulled uses a **pinned revision and hash/signature verification**. `npm install` itself never downloads heavy models. See [distribution.md](distribution.md).

Why Sysora's own models for the host tiers: no pretrained model exists for "predict memory exhaustion on this class of host", the models are tiny, they carry no third-party license obligations, and their ONNX parity with PyTorch can be tested.

### Third-party candidates

License and size facts below were checked against Hugging Face model cards and pages on 2026-12-11. **Re-verify the license and pin an exact revision before use.**

| Candidate | Possible role | Size | License (per model card) | Notes |
|---|---|---|---|---|
| [all-MiniLM-L6-v2](https://huggingface.co/sentence-transformers/all-MiniLM-L6-v2) | Embed baseline at the Hub | ~22.7M params; ONNX ≈ 90 MB FP32, ≈ 23 MB INT8 | Apache-2.0 | General text model. Compare against lexical search and a contrastively fine-tuned variant. |
| [Chronos-Bolt-Tiny](https://huggingface.co/amazon/chronos-bolt-tiny) | Zero-shot time-series baseline in the Lab | ~9M params (8.65M F32 ≈ 35 MB) | Apache-2.0 | Not for hosts unless it beats Nano in benchmarks and runs in a light runtime. ONNX export not verified. |
| [IBM Granite TTM r2](https://huggingface.co/ibm-granite/granite-timeseries-ttm-r2) | Same as above | ~805k params reported by secondary sources, **not confirmed** on the model card | Apache-2.0 (Granite line; IBM's separate research releases differ) | Loads through the `granite-tsfm` package. Confirm which release you use. |
| [Qwen3-4B](https://huggingface.co/Qwen/Qwen3-4B), Qwen3-1.7B | Reasoner base | ~1–3 GB at Q4 | Apache-2.0 (4B confirmed on the card; 1.7B only via secondary sources) | Candidates named in the specification. |
| SmolLM3-3B, Qwen2.5-Coder-1.5B-Instruct, OLMo 2 1B | Reasoner alternatives | ~1–2 GB at Q4 | **Not verified** | Check before shortlisting. |

Time-series foundation models are included as **comparators**, not as planned host components. They are the kind of strong baseline the research question requires Sysora's compact models to beat or match at lower cost.

## Micro-agents (Sysora Nano)

A micro-agent is a specialized module **inside the same Rust daemon**. It is not necessarily a separate process and not necessarily an LLM. Micro-agents share collection, windows, the scheduler and the runtime. **No Python is loaded on the host.**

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

### Base model candidates (verify license and current revision first)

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

An isolated, reproducible environment that generates controlled load and faults: memory leak, disk/inodes exhaustion, degradation, deadlocks, crashes, regressions and latency.

- **Ground truth recorded per run:** scenario, configuration, seed, start, cause, symptoms, action, result, version.
- **Outputs:** metrics, logs, traces, patches and trajectories in Parquet/JSONL. Raw events, features and labels are kept separate.
- Start with Docker; Kubernetes/Chaos Mesh later.
- **Faults are never injected in production.**

## Benchmarks and methodology

- **Compare:** rules, independent local ML, centralized ML, and (future) distributed/federated ML. For the LLM: original, original + RAG, QLoRA, and the full system with tools.
- **Ablations:** without adaptive observability, without the predictor, without correlation, without the verifier.
- **Slice by** incident type, environment, hardware and load.
- **Metrics:** PR-AUC, precision/recall/F1, false alarms per host per day, prediction lead time, horizon error, calibration/Brier score, top-k root cause, tool success, groundedness, safe-remediation rate, regressions, MTTR, tokens per episode, CPU/RSS, application p95/p99, event loss, traffic and inference latency.
- **Rigor:** temporal and per-host/scenario splits, fixed seeds, confidence intervals. Publish scripts, hardware, versions and **negative results**.
