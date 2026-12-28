import json
from collections.abc import Mapping
from pathlib import Path
from typing import Any

import numpy as np

from ..safetensors_io import Tensor, dumps
from .reference import Array, autoencoder_error, gru, tcn

SEED = 20_261_219
CHANNELS = 3
STEPS = 8
CASES = 6
SCALE = 0.45


def _tensor(array: Array) -> Tensor:
    return Tensor(tuple(array.shape), tuple(float(value) for value in array.reshape(-1)))


def _round32(array: Array) -> Array:
    return array.astype(np.float32).astype(np.float64)


def _round16(array: Array) -> Array:
    return array.astype(np.float16).astype(np.float64)


def _random(rng: np.random.Generator, *shape: int) -> Array:
    return _round32(rng.normal(0.0, SCALE, size=shape))


def gru_weights(rng: np.random.Generator) -> dict[str, Array]:
    hidden = 5
    return {
        "gru.weight_ih": _random(rng, 3 * hidden, CHANNELS),
        "gru.weight_hh": _random(rng, 3 * hidden, hidden),
        "gru.bias_ih": _random(rng, 3 * hidden),
        "gru.bias_hh": _random(rng, 3 * hidden),
        "layers.0.weight": _random(rng, 3, hidden),
        "layers.0.bias": _random(rng, 3),
    }


def tcn_weights(rng: np.random.Generator) -> dict[str, Array]:
    return {
        "tcn.0.weight": _random(rng, 4, CHANNELS, 3),
        "tcn.0.bias": _random(rng, 4),
        "tcn.1.weight": _random(rng, 4, 4, 3),
        "tcn.1.bias": _random(rng, 4),
        "layers.0.weight": _random(rng, 2, 4),
        "layers.0.bias": _random(rng, 2),
    }


def autoencoder_weights(rng: np.random.Generator) -> dict[str, Array]:
    width = CHANNELS * STEPS
    return {
        "layers.0.weight": _random(rng, 6, width),
        "layers.0.bias": _random(rng, 6),
        "layers.1.weight": _random(rng, width, 6),
        "layers.1.bias": _random(rng, width),
    }


HEADS = {"gru": ["sigmoid"], "tcn": ["sigmoid"], "autoencoder": ["relu", "identity"]}


def _inputs(rng: np.random.Generator) -> list[Array]:
    return [_round32(rng.normal(0.0, 1.0, size=CHANNELS * STEPS)) for _ in range(CASES)]


def _forward(name: str, weights: Mapping[str, Array], values: Array) -> list[float]:
    activations = HEADS[name]
    if name == "gru":
        return [float(item) for item in gru(weights, activations, values, CHANNELS)]
    if name == "tcn":
        return [float(item) for item in tcn(weights, activations, values, CHANNELS)]
    return [autoencoder_error(weights, activations, values)]


def weight_sets() -> tuple[dict[str, dict[str, Array]], list[Array]]:
    rng = np.random.default_rng(SEED)
    sets = {
        "gru": gru_weights(rng),
        "tcn": tcn_weights(rng),
        "autoencoder": autoencoder_weights(rng),
    }
    return sets, _inputs(rng)


def build() -> tuple[dict[str, bytes], dict[str, Any]]:
    sets, inputs = weight_sets()
    files: dict[str, bytes] = {}
    expected: dict[str, Any] = {"channels": CHANNELS, "steps": STEPS, "models": {}}
    for name, weights in sets.items():
        files[f"{name}.safetensors"] = dumps(
            {key: _tensor(value) for key, value in weights.items()}
        )
        expected["models"][name] = {
            "file": f"{name}.safetensors",
            "activations": HEADS[name],
            "cases": [
                {"input": value.tolist(), "output": _forward(name, weights, value)}
                for value in inputs
            ],
        }
    halved = {key: _round16(value) for key, value in sets["gru"].items()}
    files["gru-f16.safetensors"] = dumps(
        {key: _tensor(value) for key, value in halved.items()}, "F16"
    )
    expected["models"]["gru-f16"] = {
        "file": "gru-f16.safetensors",
        "activations": HEADS["gru"],
        "cases": [
            {"input": value.tolist(), "output": _forward("gru", halved, value)} for value in inputs
        ],
    }
    return files, expected


def render_expected(expected: Mapping[str, Any]) -> str:
    return json.dumps(expected, indent=1, sort_keys=True, allow_nan=False) + "\n"


def write(directory: Path) -> None:
    files, expected = build()
    directory.mkdir(parents=True, exist_ok=True)
    for name, blob in files.items():
        (directory / name).write_bytes(blob)
    (directory / "expected.json").write_text(render_expected(expected), encoding="utf-8")
