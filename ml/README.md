# sysora-ml

Python tooling for the models that ship with Sysora. It builds, serializes and verifies the **model packs** the Rust agent loads at start-up, trains a small model on recorded runs, and is the only place in the repository where model code is written in Python.

The pack tooling and the evaluation have no runtime dependencies. They own the *contract* between the Python side and the Rust runtime: the manifest schema, the tensor layout, the input normalization and the digests. Training adds numpy as the `train` extra, and distillation adds torch and `chronos-forecasting` as the `teacher` extra. Datasets, exporters from deep-learning frameworks and the training of the language models arrive with the later milestones.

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
| `sysora_ml.evaluation` | Reads traces, alerts and fault timelines, scores alerts per event with bootstrap intervals, runs the baseline B1 and compares two detectors on the same runs ([evaluating a detector](../docs/evaluation.md)) |
| `sysora_ml.bench` | Reads a directory of Lab runs and writes the report: baseline tables with intervals, costs, robustness and the faults that could not run ([the Bench](../docs/bench.md)) |
| `sysora_ml.teacher` | Scores every round of recorded runs with a forecasting model, `amazon/chronos-bolt-tiny`, and writes the teacher file that training mixes into its labels ([distillation](../docs/training.md#distillation-from-a-forecasting-model)) |
| `sysora_ml.training` | Replays traces into the windows the agent sees, labels them, splits the runs, trains a perceptron with numpy, scores it against two baselines and writes a pack and a report ([training a model](../docs/training.md)) |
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

| Command | What it does |
| --- | --- |
| `fixture` | Writes the pack used to test the Rust loader |
| `verify` | Verifies the digests of a pack |
| `evaluate` | Scores the alerts of a detector against a fault timeline ([evaluating a detector](../docs/evaluation.md)) |
| `report` | Scores a directory of Lab runs with B0 to B3 and the oracle and writes `report.md` and `report.json`, and refuses to compare runs of different agents ([the Bench](../docs/bench.md)) |
| `compare` | Compares the alerts of a detector with a baseline, or with other alerts, on the same runs |
| `teach` | Scores every round of recorded runs with a forecasting model, for distillation. It needs the `teacher` extra |
| `train` | Trains a small model on recorded runs and writes it as a model pack. It needs the `train` extra |

## Training a model

```console
$ cd ml
$ uv sync --extra train
$ uv run sysora-ml train --runs runs --out model --id nano-memory --domain memory \
    --license Apache-2.0 --feature mem.used_percent --window 30 \
    --label future-level --target mem.used_percent --level 90 --horizon 60s
```

The command reads the runs in `runs/`, trains on some of them, and writes `model/pack`, a pack that `sysora models install` accepts, and `model/report.json`, with the figures on the runs that were held out and the warnings about what they cannot show. Without numpy it prints how to install it and exits with 2, and the other commands keep working. [Training a model](../docs/training.md) describes the labels, the split, the thresholds and the limits of the report.

## The contract test

Two test suites keep both languages honest against the same bytes:

- `tests/fixtures/pack` is a committed pack produced by `sysora_ml.fixture`, together with `expected.toml`, which lists inputs, the scores Python computed for them and a few normalization checks. The network has four layers, one per supported activation.
- The Python suite regenerates the pack and fails if a single byte differs from the committed files.
- The Rust suite in `crates/models/tests/python_contract.rs` opens the same directory, verifies it, loads it and checks that `f32` inference and normalization agree with the Python values within `1e-5`. The pack carries `interval_ms = 1000`, and the same test reads it back, so the two sides agree on the key and its unit.

When the format changes, regenerate the fixture and commit both sides together:

```console
$ cd ml
$ PYTHONPATH=src python3 -m sysora_ml fixture --out tests/fixtures/pack
```

### Windows

The windows that a model sees have a second fixture. `tests/fixtures/windows/cases.json` is written by hand. Each case lists the interval, the window, the features with their normalization, and the rounds, with the readings and the interruptions of each round and the input that the model must get, or `null` when it must stay silent. `tests/test_windows_contract.py` replays the cases with `replay_windows` and `normalize`, and `crates/agent/tests/windows_contract.rs` replays them through `Agent::replay` with a model that records its input. Nothing generates the file, so a change that alters a window on either side fails until the expectation is changed on purpose, on both sides, in the same commit.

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

The package covers the pack format, the evaluation of detectors on recorded runs, distillation from a forecasting model and a training pipeline for small perceptrons. It trained `sysora-trained`, the pack that ships with the agent, on 80 runs recorded in four virtual machines ([its card](../models/sysora-trained/README.md)). The runs are not published, because their traces carry the identity of the machines that recorded them. The roadmap in [docs/roadmap.md](../docs/roadmap.md) tracks when datasets and the training of the other models arrive.

## Language model data and training

Four packages prepare the training and the evaluation of a language model. `sysora_ml.cards` validates dataset cards, `sysora_ml.trajectories` validates, redacts, gates and splits agent trajectories, `sysora_ml.lm` holds the training entry points and the GGUF export, and `sysora_ml.lmeval` scores a model by running its patches against hidden tests. The commands are `sysora-ml card`, `sysora-ml trajectories`, `sysora-ml lm sft|qlora|distill|dpo|eval|gguf`.

No language model has been trained with these pipelines and nothing ran on a GPU. The losses are implemented in numpy and unit tested, and the code that drives torch is unverified. The optional `lm` extra pins the libraries it needs, and the default install does not need them. Read [docs/datasets.md](../docs/datasets.md) and [docs/lm-training.md](../docs/lm-training.md) before relying on any of it.

## Features, architectures, calibration and schema 2 packs

- `sysora-ml features golden --out FILE` writes the golden vectors of the [feature specification](../docs/features.md). `sysora_ml.features` is the Python implementation, in pure Python, and a test fails when the generator no longer writes the committed `tests/fixtures/features/golden-v1.json`, which the Rust suite also reads.
- `sysora_ml.architectures` holds numpy reference forward passes of the GRU, the causal TCN and the autoencoder. `sysora-ml architectures fixture --out DIR` writes seeded weights, an `f16` copy and the expected outputs that `crates/models/tests/architectures_golden.rs` checks, and `sysora-ml architectures pack-fixture --out DIR` writes a schema 2 pack with raw readings, calibrated expected scores and a shadow model, that `crates/models/tests/pack_v2.rs` loads.
- `sysora_ml.calibration` holds identity, logistic and percentile calibrations, `fit_percentile` and a JSON form of a fitted baseline. `sysora_ml.pack2` renders a schema 2 manifest.
- `sysora-ml compare --run TRACE TIMELINE RECORDS --shadow` compares the records as they ran with the records counting the findings of shadow models, on the same runs.

Not built: training of these architectures, the behavioral encoder, per-host adaptation and the export with a generated model card.
