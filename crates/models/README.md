# sysora-models

Small models that ship with Sysora, the integrity checks that guard them, and the CPU inference that runs them.

- `Model` is the trait every model implements: a fixed input length, a fixed output length, a memory footprint and `predict`.
- `DenseNetwork` is a pure Rust multilayer perceptron with `relu`, `tanh`, `sigmoid` and identity activations. It has no runtime dependencies and handles the 10k to 100k parameter models of the Nano and Predictor tiers in microseconds.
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

## Budget

`MemoryBudget` caps the memory the loaded models may use. Models load in manifest order, so list the most important first. A file larger than the remaining budget plus an allowance of 64 KiB for its header is refused before it is read. Any other file is read, and its model is refused as over budget only if the loaded network needs more than the remaining budget: the budget counts the network, not the file.
