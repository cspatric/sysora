# 0004. Host model memory budget of 100 MB

- **Status:** Accepted
- **Date:** 2026-12-11
- **Deciders:** Project owner

## Context

Sysora runs small models on every monitored host, which can be as small as an Ubuntu machine with 4 GB of RAM, and applications must never depend on the agent. The specification suggested starting with models of 10k–100k parameters (up to about 1M) and a full daemon target of ≤ 100 MB RSS, without separating the footprint of the agent from the footprint of its models.

The project owner has stated that models may use up to 100 MB on the host. That is much more than a 1M-parameter model needs (about 4 MB in FP32), and it opens the door to third-party time-series and embedding models, but it does not make room for any practical LLM: the smallest instruct models found are already about 105 MB (SmolLM2-135M, Q4_K_M) or larger.

## Decision

Host-side models may use, **combined, up to 100 MB of resident memory** (weights, activations and inference buffers). This is a **ceiling, not a target**.

- The budget is configurable (`models.host_budget_mb`, default ceiling 100) and **enforced by the agent**: a model that does not fit is not loaded.
- The agent's own baseline target is tracked separately: the agent without optional host-side models should stay ≤ 100 MB RSS. The inference runtime's code counts toward this baseline, not toward the model budget.
- The budget limits memory only. The CPU target (≤ 1% of one core on average) still applies, so larger host-side models run infrequently and off the application's request path.
- LLMs do not run on hosts. The Reasoner remains a central, optional component.
- Smaller remains preferred: a bigger model is accepted only when benchmarks show it beats a smaller model or a statistical baseline.

## Alternatives considered

- **Keep host models ≤ ~1M parameters** — consistent with the original guidance, but needlessly rules out strong small pretrained models and a larger Predictor if benchmarks favor them.
- **No explicit cap** — risks unbounded growth of the agent on small hosts and breaks the promise that the agent is light.
- **100 MB total for agent plus models** — stricter and simpler to state, but it would leave very little for models once the agent's own footprint is counted. This ADR assumes the 100 MB applies to models only; if the intent was a combined limit, this ADR must be revised.

## Consequences

- **Positive:** room for a larger Predictor and for third-party models such as a quantized text embedder or a small time-series foundation model, with a clear, enforceable limit.
- **Negative:** worst-case resident footprint of the agent plus models is about 200 MB, roughly 5% of a 4 GB host; this must be justified by benchmarks, and the budget must be tested under memory pressure.
- **Follow-ups:** define exactly what counts toward the 100 MB once the inference runtime is chosen (Candle, tract or ONNX Runtime); measure real resident memory on a 4 GB host; decide behavior when the budget is exceeded (skip the model, fall back to tier 0 statistics, and report it).
