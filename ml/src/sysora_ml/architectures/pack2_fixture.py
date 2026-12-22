import json
from pathlib import Path
from typing import Any

import numpy as np

from ..calibration import Calibration
from ..features import FeatureDef, FeatureSet, ready
from ..pack2 import Entry2, Output2, write_pack
from ..safetensors_io import dumps
from .fixture import CHANNELS, HEADS, STEPS, _forward, _round16, _tensor, weight_sets
from .reference import Array

SCALES = ((50.0, 20.0), (30.0, 15.0), (1.0, 2.0))
SERIES = ("mem.used_percent", "cpu.busy_percent", "pressure.some_avg10")
INTERVAL_MS = 1_000
LABELED = 2


def feature_defs() -> list[FeatureDef]:
    defs = []
    for index, (series, (mean, std)) in enumerate(zip(SERIES, SCALES, strict=True)):
        labels = {"resource": "memory"} if index == LABELED else {}
        defs.append(
            FeatureDef("window", series=series, labels=labels, window=STEPS, mean=mean, std=std)
        )
    return defs


def _raw(values: Array) -> list[list[float]]:
    rows = []
    for index, (mean, std) in enumerate(SCALES):
        row = values[index * STEPS : (index + 1) * STEPS]
        rows.append([round(float(value) * std + mean, 6) for value in row])
    return rows


def _outputs() -> dict[str, list[Output2]]:
    return {
        "gru-shadow": [
            Output2("pressure", Calibration("identity"), (0.4, 0.6)),
            Output2("saturation", Calibration("logistic", center=0.4, scale=0.1), (0.7, 0.9)),
            Output2("stall", Calibration("percentile", points=(0.2, 0.3, 0.4, 0.5, 0.6))),
        ],
        "tcn-active": [
            Output2("load", Calibration("identity"), (0.5, 0.8)),
            Output2("burst", Calibration("logistic", center=0.5, scale=0.2)),
        ],
        "ae-active": [
            Output2(
                "reconstruction",
                Calibration("percentile", points=(0.0, 0.5, 1.0, 2.0, 4.0)),
                (0.8, 0.95),
            )
        ],
        "gru-half": [
            Output2("a", Calibration("identity")),
            Output2("b", Calibration("identity")),
            Output2("c", Calibration("identity")),
        ],
    }


def build() -> tuple[dict[str, Any], str, list[Entry2], dict[str, Any]]:
    sets, inputs = weight_sets()
    half = {key: _round16(value) for key, value in sets["gru"].items()}
    plan = {
        "gru-shadow": ("gru", sets["gru"], "F32", "shadow", "2"),
        "tcn-active": ("tcn", sets["tcn"], "F32", "active", "1"),
        "ae-active": ("autoencoder", sets["autoencoder"], "F32", "active", "1"),
        "gru-half": ("gru", half, "F16", "active", "1"),
    }
    outputs = _outputs()
    defs = feature_defs()
    feature_set = FeatureSet(defs)
    entries = []
    expected: dict[str, Any] = {"models": {}}
    for model_id, (architecture, weights, dtype, mode, version) in plan.items():
        blob = dumps({key: _tensor(value) for key, value in weights.items()}, dtype)
        activations = HEADS[architecture]
        entries.append(
            Entry2(
                id=model_id,
                tier="predictor",
                domain="memory",
                architecture=architecture,
                activations=activations,
                license="Apache-2.0",
                features=defs,
                outputs=outputs[model_id],
                blob=blob,
                precision=dtype.lower(),
                mode=mode,
                version=version,
                card="MODEL_CARD.md",
                interval_ms=INTERVAL_MS,
            )
        )
        cases = []
        for value in inputs:
            rows = _raw(value)
            extracted = feature_set.extract([ready(row) for row in rows]).values
            raw = _forward(architecture, weights, np.array(extracted))
            calibrated = [
                output.calibration.apply(item)
                for output, item in zip(outputs[model_id], raw, strict=True)
            ]
            cases.append({"readings": rows, "raw": raw, "calibrated": calibrated})
        expected["models"][model_id] = {"mode": mode, "cases": cases}
    card = (
        "# Contract fixture pack\n\nSynthetic weights drawn from a seeded generator; "
        "they exist to test the loader and carry no trained behaviour.\n"
    )
    return {"channels": CHANNELS}, card, entries, expected


def write(directory: Path) -> None:
    _, card, entries, expected = build()
    write_pack(directory, "contract-v2", "0.2.0", entries, card)
    (directory / "expected.json").write_text(
        json.dumps(expected, indent=1, sort_keys=True, allow_nan=False) + "\n", encoding="utf-8"
    )
