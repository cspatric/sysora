# 0038. Inference runtime and compact architectures, decided by measurement

- **Status:** Accepted
- **Date:** 2026-12-18
- **Deciders:** Project owner

## Context

The `models` crate ran only perceptrons, with its own forward pass. The research plan and the model plan call for a recurrent network, a small temporal convolutional network and an autoencoder, and say the inference runtime must be chosen before more models are added ([ADR 0004](0004-host-model-memory-budget.md) left the accounting open until then). The candidates were ONNX Runtime, tract, Candle, and a forward pass of our own. The constraints are those of the agent: a 2 to 4 GB host, the models budget of 100 MB, at most 5 ms per inference, a small binary, dependencies that pass `cargo deny` with permissive licenses, and no `unsafe` in the Sysora crates.

The same three models were built at a size a Nano or Predictor model could have, with random weights from a seeded generator, on four channels of twelve steps (48 inputs):

| Model | Shape | Parameters |
| --- | --- | --- |
| GRU | hidden 32, head 32 to 2 | 3714 |
| TCN | three causal layers of 16 channels, kernel 3, dilations 1, 2 and 4, head 16 to 2 | 1810 |
| Autoencoder | 48 to 16 to 48 | 1600 |

Each runtime ran the same weights, from ONNX files written with the `onnx` Python package and from safetensors. All of it ran on this development host, a workstation, with other builds running, one core, a release build with `lto`, `strip` and `panic = "abort"`, 500 warm-up runs and 5000 timed runs per model. The scratch programs live outside the repository and are not part of it.

## Measurements

| | Own forward pass | tract 0.21.21 | Candle 0.9.2 | ONNX Runtime 1.32.0 |
| --- | --- | --- | --- | --- |
| How it was run | Rust, `sysora-models` | Rust, ONNX file | Rust, `candle-nn` API | Python wheel, ONNX file |
| Release binary that loads and runs the three models | 0.48 MB | 14.5 MB | 1.7 MB | not a Rust build: the wheel holds a 36.6 MB module |
| Median latency, GRU | 33.9 µs | 95.2 µs | 115.2 µs | 21.6 µs |
| Median latency, TCN | 23.8 µs | 40.1 µs | 17.1 µs | 16.1 µs |
| Median latency, autoencoder | 0.9 µs | 4.0 µs | 4.7 µs | 10.4 µs |
| 99th percentile, slowest model | 49.9 µs | 141.0 µs | 212.8 µs | 44.0 µs |
| Resident memory added by loading the three models | 48 KB | 7.9 MB | 0.4 MB | 10.3 MB |
| Operators needed | none | GRU, Conv, Gemm, Relu, Sigmoid, Tanh, ReduceMean ran | GRU, Conv1d, Linear ran through the Rust API; ONNX loading was not tried | the same ONNX operators ran |

Notes on how far the table goes:

- The ONNX Runtime row comes from Python, whose calls add overhead, so its latencies are not a Rust build's. Its size is the size of the compiled module in the wheel; a static build into the agent was not made.
- Own, tract and Candle printed the same sum of outputs over the 5500 runs of each model to three decimals, so they computed the same function. The ONNX files also reproduced the numpy reference of the test fixtures to `3e-7` in ONNX Runtime. The tract run was not compared with the numpy reference.
- Every latency is two or three orders of magnitude below the 5 ms target, so latency does not separate the candidates; size and memory do.
- The own forward pass with the same weights reads the ONNX-independent safetensors file. The binary size includes `safetensors` and the standard library, so it is an upper bound on what the runtime adds.

## Decision

We will keep the forward pass in the `models` crate: no inference dependency. It now implements the GRU, a causal TCN and the autoencoder next to the perceptron, loads each from safetensors with a manifest, an integrity check and memory accounting, and is tested against numpy references on fixed weights to `2e-5`. A latency test fails above 5 ms per inference and passed with a median of 0.025, 0.012 and 0.006 ms on the small fixtures in a debug build.

We will accept `f16` weights on disk, converted to `f32` when loaded. On the fixture GRU the outputs of an `f16` file differ from those of the `f32` file by at most `4.9e-5`, and the file is half the size (768 bytes against 1104). The loaded model uses the same memory.

We will not load ONNX files and will not add `int8`.

## Alternatives considered

- **tract.** The best fit among the runtimes for a Rust agent: it loaded and ran all three ONNX models. It added 14 MB to the binary, 30 times more than the whole own build, and 7.9 MB of resident memory for three models of 7 KB of weights, and it was three to four times slower than the own pass on the GRU and the autoencoder. Its operator coverage would matter for a model we do not write ourselves, and we have none.
- **Candle.** Small for a framework, 1.7 MB, and the TCN was the fastest of the Rust options. It is a tensor library, not a loader of ONNX files in this build, and the GRU was the slowest. It would have been a second implementation to test against numpy for no gain.
- **ONNX Runtime.** The fastest GRU in the table, from Python. A build that links it is a native library of tens of megabytes with its own build and supply chain, which does not fit a 2 GB host that is meant to run a small agent. The measurement says it would add 10 MB of resident memory for three small models.
- **`int8`.** It saves disk, not resident memory, because the weights would be converted to `f32` to run, and it costs accuracy that was not measured on a trained model. The models here are tens of kilobytes, so there is nothing to save. A kernel that computes in `int8` would be a new implementation to test, and there is no trained model that needs it.

## Consequences

- **Positive:** the binary and the resident memory stay small, there is no new dependency to audit, the forward pass is plain safe Rust that a reviewer can read, and each architecture has a reference in another language that checks it. The agent's budget accounting now counts the recurrent and convolutional scratch buffers.
- **Negative:** each new architecture is code we write and test, where a runtime would have given operators for free. A model that needs an operator we do not have cannot be loaded until we write it. The own forward pass has no blocked matrix kernel, so a model much larger than these would be slower than tract or ONNX Runtime would be, and this decision was measured on models of 100 to 4000 parameters only.
- **Follow-ups:** repeat the measurement if a model above 100 000 parameters or a transformer is ever proposed. Measure on a 2 GB host, not on the workstation. Measure the accuracy of `f16` and `int8` on a trained model before changing the decision. Compare the tract output with the numpy reference if tract is ever adopted.
