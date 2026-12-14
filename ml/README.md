# sysora-ml

Python tooling for the models that ship with Sysora. It builds, serializes and verifies the **model packs** the Rust agent loads at start-up, and it is the only place in the repository where model code is written in Python.

The package has no runtime dependencies. It owns the *contract* between the Python side and the Rust runtime: the manifest schema, the tensor layout, the input normalization and the digests. Training code, datasets and exporters from deep-learning frameworks build on top of it and arrive with the later milestones.

## What a pack is

A pack is a directory with a `manifest.toml` and one `.safetensors` file per model:

```text
models/
├── manifest.toml
├── nano-memory.safetensors
└── nano-storage.safetensors
```

The manifest declares each model's tier, domain, input window, per-feature normalization, activations, thresholds, license and SHA-256 digest. The agent verifies the digest before it reads a single weight, and it refuses any model that does not fit the configured memory budget. The [pack format](../crates/models/README.md#pack-format) is specified by the [sysora-models](../crates/models/README.md) crate, which implements the loader on the Rust side, and [docs/models.md](../docs/models.md) explains where the models fit in the product.

| Module | Responsibility |
| --- | --- |
| `sysora_ml.safetensors_io` | Reads and writes `F32` safetensors files, deterministically |
| `sysora_ml.network` | The reference multi-layer perceptron: layers, activations, `predict` |
| `sysora_ml.manifest` | Manifest dataclasses, validation and TOML rendering |
| `sysora_ml.pack` | `PackBuilder` to write a pack and `verify` to check one |
| `sysora_ml.fixture` | The deterministic pack used by the cross-language contract test |
| `sysora_ml.evaluation` | Reads traces, alerts and fault timelines, scores alerts per event with bootstrap intervals, and runs the baseline B1 ([evaluating a detector](../docs/evaluation.md)) |
| `sysora_ml.cli` | The `sysora-ml` command |

## Building a pack

```python
import tempfile
from pathlib import Path

from sysora_ml import InputSpec, Layer, Network, PackBuilder, Thresholds, verify
from sysora_ml.pack import feature

network = Network(
    (
        Layer(weight=((0.5, -0.25), (0.1, 0.2)), bias=(0.0, 0.1), activation="relu"),
        Layer(weight=((1.0, -1.0),), bias=(0.0,), activation="sigmoid"),
    )
)

pack = PackBuilder(name="example", version="0.1.0")
pack.add(
    id="nano-memory",
    tier="nano",
    domain="memory",
    network=network,
    input=InputSpec(window=2, features=(feature("mem.used_percent", mean=50.0, std=20.0),)),
    thresholds=Thresholds(warning=0.7, critical=0.9),
    license="Apache-2.0",
)

with tempfile.TemporaryDirectory() as directory:
    root = Path(directory)
    pack.write(root)
    assert verify(root) == []
```

`PackBuilder.add` checks that the network takes exactly `window × features` inputs and produces a single score, so a mismatched model fails when it is built and not when an agent tries to load it.

## Command line

```console
$ python -m sysora_ml fixture --out /tmp/pack
$ python -m sysora_ml verify /tmp/pack
every model verified
```

`verify` exits with status 1 and names each model whose file is missing, unreadable or does not match its digest. The Rust equivalent is `sysora models verify`.

## The contract test

Two test suites keep both languages honest against the same bytes:

- `tests/fixtures/pack` is a committed pack produced by `sysora_ml.fixture`, together with `expected.toml`, which lists inputs, the scores Python computed for them and a few normalization checks. The network has four layers, one per supported activation.
- The Python suite regenerates the pack and fails if a single byte differs from the committed files.
- The Rust suite in `crates/models/tests/python_contract.rs` opens the same directory, verifies it, loads it and checks that `f32` inference and normalization agree with the Python values within `1e-5`.

When the format changes, regenerate the fixture and commit both sides together:

```console
$ cd ml
$ PYTHONPATH=src python3 -m sysora_ml fixture --out tests/fixtures/pack
```

## Development

The tooling needs Python 3.11 or newer and uses [uv](https://docs.astral.sh/uv/) for the development environment. `uv.lock` pins the linters and the type checker.

```console
$ cd ml
$ uv run python -m unittest discover -s tests
$ uv run ruff check .
$ uv run ruff format --check .
$ uv run mypy
```

Without uv, the tests run straight from the source tree:

```console
$ PYTHONPATH=src python3 -m unittest discover -s tests
```

## Status

The package covers the pack format and the evaluation of detectors on recorded runs. Nothing here trains a model yet, and no trained weights are published: the agent falls back to its statistical observers until a pack is installed. The roadmap in [docs/roadmap.md](../docs/roadmap.md) tracks when training pipelines and datasets arrive.
