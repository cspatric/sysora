# 0007. Models and statistical detectors are observers

- **Status:** Accepted
- **Date:** 2026-12-11
- **Deciders:** Project owner

## Context

Sysora finds problems with two kinds of component. **Statistical detectors** are code with no weights: a threshold, a linear forecast of exhaustion, a robust deviation from a baseline, a sustained level shift. **Small models** are trained networks that score a window of recent measurements ([models.md](../models.md)). Both need the same things:

- a bounded history of series as input, read in windows;
- findings as output, each with a severity and evidence;
- hysteresis, so that one noisy round does not raise and clear an alert;
- grouping of findings into incidents, and delivery to the same sinks;
- isolation, so that a bug or a bad weight file cannot take the agent down and the host keeps being observed.

[ADR 0006](0006-ship-small-models-with-the-install.md) ships the small models inside the install and requires the agent to fall back to statistical detection when a model is rejected. The research question in [vision.md](../vision.md) requires models to be compared against statistical baselines. Both are easier when the two kinds of component share one contract.

When this ADR was written there were no trained weights: the pack format, the loader, the integrity checks and the observer existed and were tested with synthetic weights. The first trained pack, `sysora-trained`, ships from `0.1.0-alpha.3`, with Lab evidence only. This ADR fixes how models plug into the agent. It does not claim that any model beats a threshold.

## Decision

We will make every detector an **observer**, and we will run small models as observers.

- There is one `Observer` trait with two methods: `name`, and `observe(update, output)`. Each round an observer receives an `Update` (the time, the round's samples and the whole series store) and writes findings, derived samples and faults to an `Output`.
- There is one `Pipeline`. It runs the observers in a fixed order every round, catches panics, and merges their output. The statistical detectors come first, then the models in manifest order, then any observer that a program embedding the agent adds with `AgentBuilder::observer`.
- A model is a `ModelObserver`. It reads the windows named in its manifest, normalizes them, runs the network, and publishes the result as the `model.score` series, labeled with the model id. The score is one number in [0, 1]. The thresholds in the manifest turn it into warning and critical findings through the same hysteresis as every other detector.
- Findings are how an observer speaks. They go through the same incident tracker, the same sinks and the same status file. A model has no private alerting, scheduling or storage.
- A model enters the agent only through a model pack: a manifest of schema 1 and safetensors weights, verified by SHA-256 and loaded inside the memory budget ([ADR 0004](0004-host-model-memory-budget.md)). A model that is missing, tampered with, unsupported or over budget is rejected with a reason, and the agent keeps running on the statistical observers.

The mechanics are described in [observers.md](../observers.md).

## Alternatives considered

- **A separate model runtime with its own scheduling, storage and alerting** — it would duplicate hysteresis, deduplication, failure handling and delivery, and two alert streams would have to be reconciled. A model score could not be thresholded or forecast like a metric. Comparing a model with a baseline would depend on glue code.
- **Models only behind the Reasoner** — every detection would depend on the Hub, which contradicts small models on every host and the offline first start of [ADR 0006](0006-ship-small-models-with-the-install.md). The Reasoner is optional and does not exist yet.
- **Models in a Python process next to the agent** — it breaks the rule that no Python runs on monitored hosts ([ADR 0002](0002-rust-as-primary-runtime-language.md)).
- **Statistical detectors as models** — a model maps a window to one number. A threshold or a forecast also carries per-series state, labels, severity levels and evidence, which that shape cannot hold.

## Consequences

- **Positive:**
  - A faulty model cannot take the agent down. A panic is caught and counted, three in a row disable only that observer and clear its open findings, a model error is a reported fault, and a bad pack leaves the agent on the statistical detectors.
  - A model score is an ordinary series. Threshold, forecast, anomaly and shift rules can watch `model.score` like any metric ([an example](../configuration.md#watching-a-model-score)).
  - Hysteresis, incident grouping, sinks, the status file and the agent's own vitals (`agent.models_loaded`, `agent.models_rejected`, `agent.observer_faults_total`) apply to models without extra code.
  - A model and a statistical baseline run on the same data and report in the same record format, which is what the benchmarks in [models.md](../models.md#benchmarks-and-methodology) need.
  - A new detector or a new model does not change the agent loop. A program that embeds the agent can add its own detector with `AgentBuilder::observer`, and gets the same scheduling, isolation, status reporting and incident grouping without touching the crates.
- **Negative:**
  - The contract is narrow. A model reads fixed windows of named series and returns one score in [0, 1]. A model with several outputs, for example failure probability at several horizons, needs several models or a new ADR that extends the contract.
  - A feature names one series exactly, by metric name and full label set. A model cannot say "any filesystem".
  - A model score enters the series store at the end of the round, so a rule that watches it sees it one round later.
  - Observers run one after another on the agent's single loop. A panic is isolated, a hang is not. A slow observer lengthens the round (`agent.tick_duration_seconds` shows it, and the default rule `agent.slow_rounds` watches it), and one that never returns stops the status file from being updated, so `sysora health` starts to fail.
  - The memory budget counts the loaded network (its parameters as f32 and its fixed structure), not the buffers that one prediction allocates. [ADR 0004](0004-host-model-memory-budget.md) says that activations and buffers count. For the small networks the difference is small, but it must be closed before larger models arrive.
  - The hysteresis of a model is fixed in code (raise after 2 rounds, clear after 3). The manifest has no key for it.
- **Follow-ups:**
  - Trained models (v0.2 in the [roadmap](../roadmap.md)) must beat the statistical baselines on the same scenarios, with measurements, before they ship in a pack.
  - [ADR 0002](0002-rust-as-primary-runtime-language.md) names ONNX as the export format for small models and leaves the inference runtime and the Python-to-Rust contract open. The first pack format covers dense networks (multilayer perceptrons): safetensors weights read by a forward pass of a few dozen lines, which is not a tensor runtime. Other architectures (GRU, TCN) and ONNX still need their own ADR, decided by measurement.
  - Decide whether models need configurable hysteresis.
