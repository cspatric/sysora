import json
import math
import random
from collections.abc import Mapping, Sequence
from pathlib import Path
from typing import Any

from .extract import FeatureSet, NotReadyError, insufficient, ready, unavailable
from .spec import SPEC_ID, SPEC_VERSION, FeatureDef

TOLERANCE = 1e-5
SEED = 20_261_218
CLOCKS = (0.0, 3_600.0, 86_399.5, 1_766_016_000.0, 1_766_102_400.0, -43_200.0)
SPECIAL = {"nan": float("nan"), "inf": float("inf")}


def _wire(values: Sequence[float]) -> list[Any]:
    return [
        "nan" if math.isnan(value) else ("inf" if value == float("inf") else value)
        for value in values
    ]


def _reading_wire(reading: Mapping[str, Any]) -> dict[str, Any]:
    reading = dict(reading)
    if reading.get("state") == "ready":
        return {"state": "ready", "values": _wire(reading["values"])}
    return reading


def _series(rng: random.Random, count: int, base: float, spread: float) -> list[float]:
    return [round(base + rng.uniform(-spread, spread), 6) for _ in range(count)]


def _case(
    name: str,
    definitions: Sequence[Mapping[str, Any]],
    readings: Sequence[Mapping[str, Any]],
    clock: float | None,
) -> dict[str, Any]:
    feature_set = FeatureSet(
        [FeatureDef.from_mapping(item, i) for i, item in enumerate(definitions)]
    )
    outcome: dict[str, Any]
    try:
        result = feature_set.extract(readings, clock)
        outcome = {
            "values": [round(value, 9) for value in result.values],
            "missing": [{"feature": index, "state": state} for index, state in result.missing],
        }
    except NotReadyError as error:
        outcome = {"error": {"feature": error.feature, "state": error.state}}
    return {
        "name": name,
        "features": list(definitions),
        "readings": [_reading_wire(item) for item in readings],
        "clock": clock,
        "expected": outcome,
    }


def build() -> dict[str, Any]:
    rng = random.Random(SEED)
    memory = _series(rng, 12, 55.0, 8.0)
    pressure = _series(rng, 12, 1.5, 1.0)
    window = {
        "kind": "window",
        "series": "mem.used_percent",
        "window": 6,
        "mean": 50.0,
        "std": 20.0,
    }
    window_labeled = {
        "kind": "window",
        "series": "pressure.some_avg10",
        "labels": {"resource": "memory"},
        "window": 6,
        "mean": 1.0,
        "std": 3.0,
    }
    delta = {"kind": "delta", "series": "mem.used_percent", "window": 5, "mean": 0.0, "std": 2.0}
    summary = {
        "kind": "summary",
        "series": "cpu.busy_percent",
        "over": 8,
        "stats": ["last", "mean", "std", "min", "max", "slope", "change"],
        "means": [40.0, 40.0, 10.0, 30.0, 50.0, 0.0, 0.0],
        "stds": [20.0, 20.0, 10.0, 20.0, 20.0, 1.0, 10.0],
    }
    calendar = {"kind": "calendar", "periods": ["hour", "weekday"]}
    cpu = _series(rng, 8, 40.0, 15.0)
    clipped = {"kind": "window", "series": "a.b", "window": 3, "mean": 0.0, "std": 1.0}
    cases = [
        _case(
            "window_pair",
            [window, window_labeled],
            [ready(memory[-6:]), ready(pressure[-6:])],
            None,
        ),
        _case("window_uses_newest_points", [window], [ready(memory)], None),
        _case("window_clips_extremes", [clipped], [ready([1e9, -1e9, 3.0])], None),
        _case("delta", [delta], [ready(memory[-6:])], None),
        _case("summary_all_statistics", [summary], [ready(cpu)], None),
        _case("summary_constant_series", [summary], [ready([40.0] * 8)], None),
        _case(
            "combined", [window, delta, summary], [ready(memory), ready(memory), ready(cpu)], None
        ),
    ]
    cases.extend(
        _case(f"calendar_{index}", [calendar], [unavailable()], clock)
        for index, clock in enumerate(CLOCKS)
    )
    cases.extend(
        [
            _case("calendar_without_clock", [calendar], [unavailable()], None),
            _case("insufficient_window", [window], [ready(memory[:4])], None),
            _case("insufficient_reported", [window], [insufficient(3, 6)], None),
            _case("unavailable_series", [window], [unavailable()], None),
            _case(
                "second_feature_not_ready",
                [window, window_labeled],
                [ready(memory), unavailable()],
                None,
            ),
            _case(
                "non_finite_reading",
                [window],
                [ready([1.0, float("nan"), 2.0, 3.0, 4.0, 5.0])],
                None,
            ),
            _case(
                "optional_missing",
                [window, {**window_labeled, "optional": True}],
                [ready(memory), unavailable()],
                None,
            ),
            _case(
                "optional_present",
                [window, {**window_labeled, "optional": True}],
                [ready(memory), ready(pressure)],
                None,
            ),
            _case(
                "optional_calendar_without_clock",
                [window, {**calendar, "optional": True}],
                [ready(memory), unavailable()],
                None,
            ),
        ]
    )
    return {
        "spec": SPEC_ID,
        "version": SPEC_VERSION,
        "tolerance": TOLERANCE,
        "cases": cases,
    }


def render() -> str:
    return json.dumps(build(), indent=2, sort_keys=True, allow_nan=False) + "\n"


def write(path: Path) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(render(), encoding="utf-8")
