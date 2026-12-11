# Models

> Proposal. Parameter counts, architectures and base-model candidates are illustrative or to be verified. None of them is a final choice without experimentation.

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

```text
collect -> clean / deduplicate / redact
  -> split by scenario, host, project and time
  -> baseline
  -> SFT with QLoRA (Transformers, PEFT, PyTorch)
  -> evaluate
  -> merge at suitable precision if needed
  -> export GGUF -> quantize Q4 -> re-evaluate
  -> publish adapters/weights, model card, license, hashes, pinned revisions, results
```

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
