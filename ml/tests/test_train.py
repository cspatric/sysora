import json
import random
import tempfile
import tomllib
import unittest
from collections.abc import Callable
from dataclasses import replace
from pathlib import Path
from typing import Any

import numpy as np

from synthetic import LEVEL, write_run
from sysora_ml.manifest import Feature, Manifest
from sysora_ml.network import Network
from sysora_ml.pack import verify
from sysora_ml.safetensors_io import loads
from sysora_ml.training.dataset import (
    Assignment,
    Dataset,
    DatasetError,
    Example,
    RunStats,
    assign_runs,
    build_dataset,
    select,
)
from sysora_ml.training.export import (
    FOOTNOTE,
    ModelIdentity,
    build_report,
    render_summary,
    write_outputs,
)
from sysora_ml.training.labels import FutureLevel
from sysora_ml.training.metrics import confusion, roc_auc
from sysora_ml.training.mlp import MlpConfig
from sysora_ml.training.runs import discover_runs
from sysora_ml.training.train import (
    TrainConfig,
    Trained,
    TrainError,
    fit_normalization,
    normalize,
    train,
)
from sysora_ml.training.windows import FeatureKey

STEP_MS = 1_000
RUNS = ("a", "b", "c", "v", "t")
ASSIGNMENT = Assignment(("a", "b", "c"), ("v",), ("t",))
QUICK = TrainConfig(mlp=MlpConfig(hidden=(8,), max_epochs=60, patience=8, seed=3))
IDENTITY = ModelIdentity(id="nano-memory-ramp", domain="memory", tier="nano", license="Apache-2.0")
WINDOW = 10
USED = FeatureKey.of("mem.used_percent")
PRESSURE = FeatureKey.of("pressure.some_avg10", {"resource": "memory"})

Sample = Callable[[random.Random], tuple[bool, list[list[float]]]]


def known(value: float | None) -> float:
    if value is None:
        raise AssertionError("the figure should have been computed")
    return value


def handmade(sample: Sample, *, features: int = 1, window: int = 3, per_run: int = 400) -> Dataset:
    generator = random.Random(11)
    examples: list[Example] = []
    stats: list[RunStats] = []
    for name in RUNS:
        positives = 0
        for index in range(per_run):
            positive, values = sample(generator)
            rows = tuple(tuple(row) for row in values)
            examples.append(Example(name, index * STEP_MS, rows, positive))
            positives += positive
        stats.append(RunStats(name, per_run, per_run, 0, positives, per_run - positives, False))
    keys = tuple(FeatureKey.of(f"metric.{index}") for index in range(features))
    return Dataset(keys, window, STEP_MS, tuple(examples), tuple(stats))


def low_means_trouble(generator: random.Random) -> tuple[bool, list[list[float]]]:
    positive = generator.random() < 0.3
    last = generator.gauss(10.0 if positive else 50.0, 3.0)
    return positive, [[generator.gauss(30.0, 10.0), generator.gauss(30.0, 10.0), last]]


def sign_clash(generator: random.Random) -> tuple[bool, list[list[float]]]:
    first = [generator.gauss(0.0, 1.0) for _ in range(3)]
    second = [generator.gauss(0.0, 1.0) for _ in range(3)]
    return (first[-1] > 0) != (second[-1] > 0), [first, second]


def flat_second_feature(generator: random.Random) -> tuple[bool, list[list[float]]]:
    positive = generator.random() < 0.3
    return positive, [[generator.gauss(0.0, 1.0) for _ in range(3)], [5.0, 5.0, 5.0]]


class NormalizationTests(unittest.TestCase):
    def examples(self) -> list[Example]:
        return [
            Example("r", 0, ((1.0, 2.0, 3.0), (10.0, 20.0, 30.0)), False),
            Example("r", 1000, ((3.0, 4.0, 5.0), (30.0, 40.0, 50.0)), True),
        ]

    def test_features_are_fitted_on_every_point_of_the_windows(self) -> None:
        keys = [FeatureKey.of("a"), FeatureKey.of("b", {"x": "y"})]
        fitted = fit_normalization(self.examples(), keys, 3)
        self.assertEqual([item.series for item in fitted], ["a", "b"])
        self.assertEqual(fitted[1].labels, {"x": "y"})
        self.assertAlmostEqual(fitted[0].mean, 3.0)
        self.assertAlmostEqual(fitted[0].std, (10 / 6) ** 0.5)
        self.assertAlmostEqual(fitted[1].mean, 30.0)

    def test_normalized_training_windows_have_no_mean_and_unit_spread(self) -> None:
        keys = [FeatureKey.of("a"), FeatureKey.of("b")]
        examples = self.examples()
        fitted = fit_normalization(examples, keys, 3)
        raw = np.array([example.windows for example in examples])
        scaled = normalize(raw, fitted).reshape(len(examples), 2, 3)
        for index in range(2):
            self.assertAlmostEqual(float(scaled[:, index, :].mean()), 0.0)
            self.assertAlmostEqual(float(scaled[:, index, :].std()), 1.0)

    def test_the_inputs_are_laid_out_one_feature_after_the_other(self) -> None:
        features = (
            Feature(series="a", mean=0.0, std=1.0, labels={}),
            Feature(series="b", mean=10.0, std=10.0, labels={}),
        )
        raw = np.array([[[1.0, 2.0, 3.0], [10.0, 20.0, 30.0]]])
        self.assertEqual(normalize(raw, features).tolist(), [[1.0, 2.0, 3.0, 0.0, 1.0, 2.0]])

    def test_extreme_values_are_clipped_like_the_agent_does(self) -> None:
        features = (Feature(series="a", mean=0.0, std=1.0, labels={}),)
        raw = np.array([[[1000.0, -1000.0, 9.5]]])
        self.assertEqual(normalize(raw, features).tolist(), [[10.0, -10.0, 9.5]])

    def test_a_feature_that_never_varies_is_refused(self) -> None:
        keys = [FeatureKey.of("a")]
        flat = [Example("r", 0, ((4.0, 4.0, 4.0),), False)]
        with self.assertRaisesRegex(TrainError, "a does not vary"):
            fit_normalization(flat, keys, 3)


class DataTests(unittest.TestCase):
    def test_a_constant_feature_stops_the_training(self) -> None:
        dataset = handmade(flat_second_feature, features=2)
        with self.assertRaisesRegex(TrainError, "metric.1 does not vary"):
            train(dataset, ASSIGNMENT, QUICK)

    def test_the_baseline_feature_must_exist(self) -> None:
        dataset = handmade(low_means_trouble)
        config = TrainConfig(mlp=QUICK.mlp, baseline_feature=1)
        with self.assertRaisesRegex(TrainError, "baseline feature"):
            train(dataset, ASSIGNMENT, config)

    def test_a_split_without_an_event_is_refused(self) -> None:
        dataset = handmade(low_means_trouble)
        kept = tuple(
            example for example in dataset.examples if not (example.run == "t" and example.positive)
        )
        with self.assertRaisesRegex(DatasetError, "test split has no positive"):
            train(replace(dataset, examples=kept), ASSIGNMENT, QUICK)


class LearningTests(unittest.TestCase):
    def test_a_baseline_is_turned_around_when_the_training_data_say_so(self) -> None:
        trained = train(handmade(low_means_trouble), ASSIGNMENT, QUICK)
        test = trained.results["test"]
        self.assertGreater(known(test.baselines["last value"].auc), 0.95)
        self.assertGreater(known(test.model.auc), 0.95)

    def test_it_says_so_when_the_model_does_not_beat_a_threshold(self) -> None:
        trained = train(handmade(low_means_trouble), ASSIGNMENT, QUICK)
        self.assertTrue(
            any("does not beat the best baseline" in warning for warning in trained.warnings)
        )

    def test_the_model_finds_what_a_threshold_cannot(self) -> None:
        config = TrainConfig(
            mlp=MlpConfig(
                hidden=(8,),
                activation="tanh",
                learning_rate=0.02,
                max_epochs=200,
                patience=25,
                seed=1,
            )
        )
        trained = train(handmade(sign_clash, features=2), ASSIGNMENT, config)
        test = trained.results["test"]
        self.assertGreater(known(test.model.auc), 0.9)
        for scores in test.baselines.values():
            self.assertLess(known(scores.auc), 0.65)
        self.assertFalse(
            any("does not beat the best baseline" in warning for warning in trained.warnings)
        )

    def test_the_same_seed_gives_the_same_weights(self) -> None:
        dataset = handmade(low_means_trouble, per_run=120)
        first = train(dataset, ASSIGNMENT, QUICK)
        second = train(dataset, ASSIGNMENT, QUICK)
        self.assertEqual(first.network, second.network)
        self.assertEqual(first.thresholds, second.thresholds)


class PipelineTests(unittest.TestCase):
    rule: FutureLevel
    dataset: Dataset
    assignment: Assignment
    trained: Trained
    report: dict[str, Any]

    @classmethod
    def setUpClass(cls) -> None:
        directory = tempfile.TemporaryDirectory()
        cls.addClassCleanup(directory.cleanup)
        root = Path(directory.name)
        for index in range(8):
            write_run(root, f"run-{index}", seed=index + 10)
        cls.rule = FutureLevel(USED, level=LEVEL, horizon_ms=20_000)
        cls.dataset = build_dataset(
            discover_runs(root), [USED, PRESSURE], window=WINDOW, rule=cls.rule
        )
        cls.assignment = assign_runs(cls.dataset.runs, seed=1)
        cls.trained = train(cls.dataset, cls.assignment, QUICK)
        cls.report = build_report(
            cls.trained, cls.dataset, cls.assignment, cls.rule, IDENTITY, QUICK
        )

    def test_held_out_runs_are_ranked_well(self) -> None:
        test = self.trained.results["test"]
        self.assertGreater(test.positives, 50)
        self.assertGreater(known(test.model.auc), 0.95)
        self.assertGreater(known(test.model.average_precision), 0.9)
        self.assertGreater(known(test.at_warning.recall), 0.9)
        self.assertGreater(test.alarms.detected_events, 0)

    def test_every_run_is_in_exactly_one_split(self) -> None:
        counts = {name: part.runs for name, part in self.trained.results.items()}
        self.assertEqual(counts, {"train": 4, "validation": 2, "test": 2})
        assigned = [
            *self.assignment.train,
            *self.assignment.validation,
            *self.assignment.test,
        ]
        self.assertEqual(sorted(assigned), sorted(stat.name for stat in self.dataset.runs))

    def test_the_thresholds_are_ordered_and_can_be_reached(self) -> None:
        thresholds = self.trained.thresholds
        self.assertGreater(thresholds.warning, 0.0)
        self.assertLessEqual(thresholds.warning, thresholds.critical)
        self.assertLessEqual(thresholds.critical, 1.0)

    def test_the_exported_network_scores_like_the_trained_model(self) -> None:
        examples = select(self.dataset, self.assignment.test)
        rows = normalize(np.array([example.windows for example in examples]), self.trained.features)
        scores = [self.trained.network.predict(row.tolist())[0] for row in rows]
        labels = [example.positive for example in examples]
        result = self.trained.results["test"]
        self.assertAlmostEqual(known(roc_auc(scores, labels)), known(result.model.auc), places=9)
        self.assertEqual(
            confusion(scores, labels, self.trained.thresholds.warning), result.at_warning
        )
        self.assertEqual(
            confusion(scores, labels, self.trained.thresholds.critical), result.at_critical
        )

    def test_the_report_is_plain_json_that_records_the_split_of_every_run(self) -> None:
        text = json.dumps(self.report, allow_nan=False)
        report = json.loads(text)
        self.assertEqual(report["schema"], 1)
        self.assertEqual(report["model"]["window"], WINDOW)
        self.assertEqual(report["model"]["interval_ms"], 1_000)
        self.assertEqual(len(report["model"]["features"]), 2)
        self.assertEqual(report["model"]["parameters"], self.trained.parameters)
        self.assertIn("reaches or exceeds 90", report["label_rule"])
        splits = {run["name"]: run["split"] for run in report["data"]["runs"]}
        self.assertEqual(sorted(set(splits.values())), ["test", "train", "validation"])
        self.assertEqual(
            sorted(name for name, split in splits.items() if split == "test"),
            sorted(self.assignment.test),
        )
        self.assertEqual(set(report["results"]), {"train", "validation", "test"})

    def test_the_warnings_name_what_the_data_cannot_show(self) -> None:
        warnings = self.report["warnings"]
        self.assertIn("only valid at an interval of 1 s", warnings[0])
        self.assertTrue(any("test split has 2 run(s)" in warning for warning in warnings))
        self.assertTrue(any("validation split has 2 run(s)" in warning for warning in warnings))


class PackTests(unittest.TestCase):
    root: Path
    dataset: Dataset
    config: TrainConfig
    trained: Trained
    report: dict[str, Any]
    manifest: Manifest

    @classmethod
    def setUpClass(cls) -> None:
        directory = tempfile.TemporaryDirectory()
        cls.addClassCleanup(directory.cleanup)
        cls.root = Path(directory.name)
        cls.dataset = handmade(sign_clash, features=2, per_run=150)
        cls.config = TrainConfig(
            mlp=MlpConfig(hidden=(4, 3), activation="tanh", max_epochs=15, patience=5, seed=2)
        )
        cls.trained = train(cls.dataset, ASSIGNMENT, cls.config)
        rule = FutureLevel(FeatureKey.of("metric.0"), level=1.0, horizon_ms=5_000)
        cls.report = build_report(cls.trained, cls.dataset, ASSIGNMENT, rule, IDENTITY, cls.config)
        cls.manifest = write_outputs(
            cls.root, cls.trained, cls.dataset, cls.report, IDENTITY, cls.config
        )

    def document(self) -> dict[str, Any]:
        return tomllib.loads((self.root / "pack" / "manifest.toml").read_text(encoding="utf-8"))

    def test_the_pack_and_the_report_are_written(self) -> None:
        self.assertEqual(verify(self.root / "pack"), [])
        self.assertTrue((self.root / "report.json").is_file())
        report = json.loads((self.root / "report.json").read_text(encoding="utf-8"))
        self.assertEqual(report["model"]["id"], "nano-memory-ramp")
        (entry,) = self.manifest.models
        self.assertEqual(entry.id, "nano-memory-ramp")
        self.assertEqual(entry.license, "Apache-2.0")

    def test_the_manifest_carries_what_the_agent_needs_to_rebuild_the_input(self) -> None:
        (entry,) = self.document()["model"]
        self.assertEqual(entry["domain"], "memory")
        self.assertEqual(entry["tier"], "nano")
        self.assertEqual(entry["architecture"], "mlp")
        self.assertEqual(entry["activations"], ["tanh", "tanh", "sigmoid"])
        self.assertEqual(entry["input"]["window"], 3)
        self.assertEqual(entry["input"]["interval_ms"], self.trained.interval_ms)
        features = entry["input"]["features"]
        self.assertEqual([item["series"] for item in features], ["metric.0", "metric.1"])
        for item, fitted in zip(features, self.trained.features, strict=True):
            self.assertAlmostEqual(item["mean"], fitted.mean)
            self.assertAlmostEqual(item["std"], fitted.std)
        self.assertAlmostEqual(entry["thresholds"]["warning"], self.trained.thresholds.warning)
        self.assertIn("sysora-ml", entry["source"])
        self.assertIn("seed 2", entry["source"])

    def test_the_weights_read_back_give_the_same_scores(self) -> None:
        (entry,) = self.document()["model"]
        blob = (self.root / "pack" / entry["file"]).read_bytes()
        loaded = Network.from_tensors(loads(blob), entry["activations"])
        for example in self.dataset.examples[:20]:
            raw = np.array([example.windows])
            row = normalize(raw, self.trained.features)[0].tolist()
            self.assertEqual(loaded.predict(row), self.trained.network.predict(row))


class SummaryTests(unittest.TestCase):
    def report(self, *, recall: float | None, delay: float | None) -> dict[str, Any]:
        part = {
            "runs": 3,
            "examples": 900,
            "positives": 40,
            "model": {"auc": 0.91, "average_precision": 0.5},
            "baselines": {"last value": {"auc": 0.7, "average_precision": 0.2}},
            "at_warning": {"recall": recall},
            "alarms": {
                "false_episodes_per_hour": 0.5,
                "detected_events": 3,
                "events": 4,
                "median_delay_seconds": delay,
            },
        }
        return {
            "model": {
                "id": "m",
                "domain": "memory",
                "window": 30,
                "features": [{}, {}],
                "interval_ms": 1000,
                "parameters": 177,
                "thresholds": {"warning": 0.5, "critical": 0.9},
            },
            "training": {"epochs_run": 12, "best_epoch": 7, "stopped_early": True},
            "label_rule": "a rule",
            "results": {"train": part, "validation": part, "test": part},
            "warnings": ["be careful"],
        }

    def test_each_split_and_each_baseline_has_a_line(self) -> None:
        text = render_summary(self.report(recall=0.8, delay=4.0))
        for name in ("train", "validation", "test"):
            self.assertIn(f"\n{name}", text)
        self.assertIn("baseline on test, last value: AUC 0.700", text)
        self.assertIn("3/4", text)
        self.assertIn("stopped early", text)
        self.assertIn("warning: be careful", text)
        self.assertNotIn(FOOTNOTE, text)

    def test_a_figure_that_cannot_be_computed_is_marked_and_explained(self) -> None:
        text = render_summary(self.report(recall=None, delay=None))
        self.assertIn("n/a", text)
        self.assertIn(FOOTNOTE, text)
        self.assertNotIn("None", text)


if __name__ == "__main__":
    unittest.main()
