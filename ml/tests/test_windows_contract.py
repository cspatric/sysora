import json
import unittest
from collections.abc import Mapping
from pathlib import Path
from typing import Any

import numpy as np

from sysora_ml.evaluation.trace import Interruption, Series, Tick, labels_of
from sysora_ml.manifest import Feature
from sysora_ml.training.train import normalize
from sysora_ml.training.windows import (
    CLOCK_STEP_TOLERANCE_MS,
    DEFAULT_CAPACITY,
    FeatureKey,
    replay_windows,
)

FIXTURE = Path(__file__).parent / "fixtures" / "windows" / "cases.json"
DOCUMENT: dict[str, Any] = json.loads(FIXTURE.read_text(encoding="utf-8"))
PLACES = 6
MIN_CASES = 10


def replayed(case: Mapping[str, Any]) -> list[list[float] | None]:
    specs = case["features"]
    keys = [FeatureKey.of(spec["series"], spec["labels"]) for spec in specs]
    features = [
        Feature(series=spec["series"], mean=spec["mean"], std=spec["std"], labels=spec["labels"])
        for spec in specs
    ]
    series = [
        Series(index, spec["series"], "ratio", "gauge", labels_of(spec["labels"]))
        for index, spec in enumerate(specs)
    ]
    ticks = [
        Tick(
            at=tick["at"],
            values={series[index]: float(value) for index, value in tick["readings"]},
            interruptions=tuple(
                Interruption(series[index].metric, series[index].labels, "counter_reset")
                for index in tick.get("interruptions", [])
            ),
        )
        for tick in case["ticks"]
    ]
    observed = {
        observation.at: observation
        for observation in replay_windows(
            ticks, keys, window=case["window"], interval_ms=case["interval_ms"]
        )
    }
    inputs: list[list[float] | None] = []
    for tick in ticks:
        observation = observed.get(tick.at)
        if observation is None:
            inputs.append(None)
            continue
        flat = normalize(np.array([observation.windows], dtype=np.float64), features)
        inputs.append([float(value) for value in flat[0]])
    return inputs


class WindowsContractTests(unittest.TestCase):
    def assert_input(self, expected: list[float] | None, actual: list[float] | None) -> None:
        if expected is None or actual is None:
            self.assertEqual(actual, expected)
            return
        self.assertEqual(len(actual), len(expected))
        for want, got in zip(expected, actual, strict=True):
            self.assertAlmostEqual(got, want, places=PLACES)

    def test_the_fixture_has_the_schema_this_test_reads(self) -> None:
        self.assertEqual(DOCUMENT["schema"], 1)

    def test_the_limits_the_replay_assumes_are_the_ones_the_fixture_records(self) -> None:
        limits = DOCUMENT["limits"]
        self.assertEqual(DEFAULT_CAPACITY, limits["capacity_per_series"])
        self.assertEqual(CLOCK_STEP_TOLERANCE_MS, limits["clock_step_tolerance_ms"])

    def test_the_fixture_exercises_runs_and_silences_alike(self) -> None:
        cases = DOCUMENT["cases"]
        self.assertGreaterEqual(len(cases), MIN_CASES)
        names = [case["name"] for case in cases]
        self.assertEqual(len(set(names)), len(names))
        outcomes = [tick["input"] is None for case in cases for tick in case["ticks"]]
        self.assertTrue(any(outcomes))
        self.assertFalse(all(outcomes))

    def test_every_tick_of_a_case_has_its_own_time(self) -> None:
        for case in DOCUMENT["cases"]:
            with self.subTest(case["name"]):
                times = [tick["at"] for tick in case["ticks"]]
                self.assertEqual(len(set(times)), len(times))

    def test_replaying_a_case_gives_the_input_the_agent_gives_the_model(self) -> None:
        for case in DOCUMENT["cases"]:
            with self.subTest(case["name"]):
                expected = [tick["input"] for tick in case["ticks"]]
                actual = replayed(case)
                self.assertEqual(len(actual), len(expected))
                for position, (want, got) in enumerate(zip(expected, actual, strict=True)):
                    with self.subTest(tick=position):
                        self.assert_input(want, got)


if __name__ == "__main__":
    unittest.main()
