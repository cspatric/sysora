# sysora-models

Small models that ship with Sysora, the integrity checks that guard them, and the CPU inference that runs them.

- `Model` is the trait every model implements: a fixed input length, a fixed output length, a memory footprint and `predict`.
- `DenseNetwork` is a pure Rust multilayer perceptron with `relu`, `tanh`, `sigmoid` and identity activations. It has no runtime dependencies and handles the 10k to 100k parameter models of the Nano and Predictor tiers in microseconds.
- `Network` is one of four architectures behind the same trait: the `DenseNetwork`, a `GruNetwork`, a causal `TcnNetwork` and an `AutoencoderNetwork`, each loaded from safetensors in `f32` or `f16` and checked as strictly as the dense one.
- `FeatureSet` turns readings into the input of a model as the [feature specification](../../docs/features.md) says, with explicit states for missing data and golden vectors shared with `ml/`.
- `Calibration` maps a raw output to a score in `[0, 1]`: identity, logistic or a percentile table.
- `ModelPack` opens a directory with a `manifest.toml` and `.safetensors` weight files, verifies every SHA-256 digest, and loads the models that pass inside a `MemoryBudget`. A model that is missing, tampered with, unsupported or over budget is rejected with a reason and never loaded, so the agent keeps working with the statistical detectors.

```rust
use sysora_models::{Activation, DenseLayer, DenseNetwork, Model};

let hidden = DenseLayer::new(
    2,
    vec![1.0, 0.0, 0.0, 1.0, 1.0, 1.0],
    vec![0.0, 0.0, -1.0],
    Activation::Relu,
)
.unwrap();
let output = DenseLayer::new(3, vec![0.5, 0.5, 1.0], vec![0.25], Activation::Identity).unwrap();
let network = DenseNetwork::new(vec![hidden, output]).unwrap();

let score = network.predict(&[2.0, 4.0]).unwrap();
assert!((score[0] - 8.25).abs() < 1e-6);
```

## Pack format

```toml
schema = 1
name = "sysora-nano"
version = "0.1.0"

[[model]]
id = "nano-memory"
tier = "nano"
domain = "memory"
file = "nano-memory.safetensors"
sha256 = "<64 hex characters>"
architecture = "mlp"
activations = ["relu", "relu", "sigmoid"]
license = "Apache-2.0"
thresholds = { warning = 0.7, critical = 0.9 }

[model.input]
window = 12
interval_ms = 10000

[[model.input.features]]
series = "mem.used_percent"
mean = 55.0
std = 20.0

[[model.input.features]]
series = "pressure.some_avg10"
labels = { resource = "memory" }
mean = 1.0
std = 3.0
```

- The weight file is a `safetensors` file with `f32` tensors `layers.{i}.weight` of shape `[outputs, inputs]` and `layers.{i}.bias` of shape `[outputs]`, one pair per entry in `activations`. This is the layout of `torch.nn.Linear`, so a trained network exports directly.
- The network input is the features in the order listed, each contributing its `window` most recent values from oldest to newest, normalized as `(value - mean) / std` and clipped to plus or minus 10. The input length must equal `window * features`.
- The network output is a single risk score in `[0, 1]`. `thresholds` turn it into warning and critical findings.
- `interval_ms` is optional: the time between two readings in milliseconds, which is the interval the model was trained at. `ModelPack::load_at` takes the interval at which the agent samples and rejects a model whose `interval_ms` differs, with the reason `it was trained on readings N ms apart but the agent samples every M ms`. `ModelPack::load` loads without that comparison, for a caller that has no interval to give. A model without the key loads at any interval, and a value of zero is an invalid input specification.
- `file` must be a plain file name. A manifest naming a path, a parent directory or an absolute path is rejected.
- Unknown keys are ignored so that newer packs still open on older agents. Unknown architectures are rejected per model, not per pack.

## Schema 2

A pack with `schema = 2` names its feature specification and its outputs, and may mark a model as `shadow`. The manifest is described in [observers.md](../../docs/observers.md#schema-2-packs) and the decision in [ADR 0037](../../docs/adr/0037-feature-spec-pack-v2-and-shadow-mode.md). `ModelPack::open` reads both schemas. Schema 1 entries get `Mode::Active`, no outputs and the features of their input specification, and a test loads the shipped schema 1 pack from this build.

## Architectures

Every architecture reads the input as the specification produces it and returns its outputs, which the manifest names. The head is a stack of dense layers `layers.{i}.weight` and `layers.{i}.bias`, one pair per entry in `activations`, as in schema 1.

| Architecture | Tensors | Reading of the input | Output |
| --- | --- | --- | --- |
| `mlp` | `layers.{i}.*` | The flat input. | The head. |
| `gru` | `gru.weight_ih` `[3H, C]`, `gru.weight_hh` `[3H, H]`, `gru.bias_ih` `[3H]`, `gru.bias_hh` `[3H]`, then the head | `C` channels of `T` steps, channel-major. The gates are in the order of `torch.nn.GRU`: reset, update, new. The state starts at zero and the head reads the last state. | The head. |
| `tcn` | `tcn.{i}.weight` `[out, in, k]`, `tcn.{i}.bias` `[out]` for up to 8 layers, then the head | The same channels by steps. Layer `i` is causal with dilation `2^i`, zero padded on the left, followed by a relu. The head reads the last step. | The head. |
| `autoencoder` | `layers.{i}.*` | The flat input, rebuilt by the stack, which must end as wide as it began. | One value, the mean squared reconstruction error. |

`precision = "f16"` reads `F16` tensors and converts them to `f32` when the model is loaded, so it halves the file and does not change the memory a loaded model uses. Another dtype than the one declared is an error. There is no `int8` path: see [ADR 0038](../../docs/adr/0038-inference-runtime-and-compact-architectures.md).

Each architecture has a numpy reference in `ml/` and the tests compare the two on fixed weights to `2e-5`. `tests/architectures_golden.rs` also holds the latency check, which takes the median of 200 predictions and fails above 5 ms; `SYSORA_LATENCY_REPORT=<file>` writes what it measured.

## Budget

`MemoryBudget` caps the memory the loaded models may use. Models load in manifest order, so list the most important first. A file larger than the remaining budget plus an allowance of 64 KiB for its header is refused before it is read. Any other file is read, and its model is refused as over budget only if the loaded network needs more than the remaining budget: the budget counts the network, not the file.
