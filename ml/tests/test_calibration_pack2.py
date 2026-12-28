import json
import math
import tempfile
import tomllib
import unittest
from pathlib import Path
from typing import Any, cast

from closeness import difference
from sysora_ml.architectures import pack2_fixture
from sysora_ml.calibration import Calibration, CalibrationError, baseline_json, fit_percentile
from sysora_ml.features import FeatureDef
from sysora_ml.manifest import ManifestError
from sysora_ml.pack2 import Entry2, Output2, render_manifest

FIXTURE = Path(__file__).parent / "fixtures" / "pack2"


class CalibrationTests(unittest.TestCase):
    def test_identity_and_logistic(self) -> None:
        self.assertEqual(Calibration("identity").apply(-1.0), 0.0)
        self.assertEqual(Calibration("identity").apply(0.3), 0.3)
        logistic = Calibration("logistic", center=2.0, scale=0.5)
        self.assertEqual(logistic.apply(2.0), 0.5)
        self.assertAlmostEqual(logistic.apply(3.0), 1 / (1 + math.exp(-2.0)))

    def test_percentile_ranks(self) -> None:
        table = Calibration("percentile", points=(0.0, 1.0, 2.0, 4.0, 8.0))
        self.assertEqual(
            [table.apply(value) for value in (-5.0, 0.0, 1.0, 3.0, 8.0, 100.0)],
            [0.0, 0.0, 0.25, 0.625, 1.0, 1.0],
        )

    def test_invalid_calibrations_are_rejected(self) -> None:
        for bad in (
            Calibration("logistic", scale=0.0),
            Calibration("logistic", center=float("nan")),
            Calibration("percentile", points=(1.0,)),
            Calibration("percentile", points=(1.0, 0.0)),
            Calibration("percentile", points=(0.0, float("inf"))),
            Calibration("mystery"),
        ):
            with self.assertRaises(CalibrationError):
                bad.validate()

    def test_a_fit_reproduces_the_quantiles_and_needs_enough_scores(self) -> None:
        scores = [float(value) for value in range(101)]
        fitted = fit_percentile(scores, points=5)
        self.assertEqual(fitted.points, (0.0, 25.0, 50.0, 75.0, 100.0))
        self.assertAlmostEqual(fitted.apply(50.0), 0.5)
        with self.assertRaises(CalibrationError):
            fit_percentile(scores[:10])
        with self.assertRaises(CalibrationError):
            fit_percentile(scores, points=1)

    def test_non_finite_scores_are_left_out_of_the_fit(self) -> None:
        scores = [float(value) for value in range(40)] + [float("nan"), float("inf")]
        fitted = fit_percentile(scores, points=3)
        self.assertEqual(fitted.points, (0.0, 19.5, 39.0))

    def test_a_baseline_round_trips_through_json(self) -> None:
        fitted = fit_percentile([float(value) for value in range(50)], points=11)
        self.assertEqual(Calibration.from_mapping(json.loads(baseline_json(fitted))), fitted)
        with self.assertRaises(CalibrationError):
            Calibration.from_mapping({"kind": "identity", "extra": 1})


class Pack2Tests(unittest.TestCase):
    def test_the_committed_fixture_is_what_the_generator_writes(self) -> None:
        with tempfile.TemporaryDirectory() as scratch:
            pack2_fixture.write(Path(scratch))
            for path in sorted(Path(scratch).iterdir()):
                committed = FIXTURE / path.name
                if path.suffix == ".json":
                    found = difference(
                        json.loads(committed.read_text(encoding="utf-8")),
                        json.loads(path.read_text(encoding="utf-8")),
                    )
                    self.assertIsNone(found, path.name)
                else:
                    self.assertEqual(path.read_bytes(), committed.read_bytes(), path.name)

    def test_the_manifest_is_schema_two_and_names_modes_and_outputs(self) -> None:
        document = tomllib.loads((FIXTURE / "manifest.toml").read_text(encoding="utf-8"))
        self.assertEqual(document["schema"], 2)
        modes = {model["id"]: model["mode"] for model in document["model"]}
        self.assertEqual(modes["gru-shadow"], "shadow")
        self.assertEqual(modes["tcn-active"], "active")
        self.assertEqual(len(document["model"][0]["outputs"]), 3)
        self.assertEqual(document["model"][0]["input"]["spec"], "sysora.features")

    def entry(self, **changes: object) -> Entry2:
        values: dict[str, object] = {
            "id": "m",
            "tier": "nano",
            "domain": "memory",
            "architecture": "mlp",
            "activations": ["sigmoid"],
            "license": "Apache-2.0",
            "features": [FeatureDef("window", series="a.b", window=2, mean=0.0, std=1.0)],
            "outputs": [Output2("score", Calibration("identity"))],
            "blob": b"x",
        }
        values.update(changes)
        return Entry2(**cast("dict[str, Any]", values))

    def test_invalid_entries_are_refused(self) -> None:
        changes: list[dict[str, object]] = [
            {"architecture": "transformer"},
            {"mode": "loud"},
            {"precision": "int4"},
            {"outputs": []},
            {
                "outputs": [
                    Output2("a", Calibration("identity")),
                    Output2("a", Calibration("identity")),
                ]
            },
            {"outputs": [Output2("a", Calibration("identity"), (0.9, 0.5))]},
            {"features": []},
        ]
        for change in changes:
            with self.assertRaises((ManifestError, ValueError)):
                render_manifest("n", "1", [self.entry(**change)], None)

    def test_duplicate_ids_are_refused(self) -> None:
        with self.assertRaises(ManifestError):
            render_manifest("n", "1", [self.entry(), self.entry()], None)

    def test_the_expected_values_depend_on_the_calibration(self) -> None:
        document = json.loads((FIXTURE / "expected.json").read_text(encoding="utf-8"))
        case = document["models"]["gru-shadow"]["cases"][0]
        self.assertNotEqual(case["raw"][1], case["calibrated"][1])


if __name__ == "__main__":
    unittest.main()
