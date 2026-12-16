import contextlib
import io
import json
import tempfile
import unittest
from collections.abc import Sequence
from pathlib import Path

import numpy as np

from synthetic import START, write_run
from sysora_ml.cli import main
from sysora_ml.evaluation.trace import load_trace
from sysora_ml.teacher import command as teacher_command
from sysora_ml.teacher.files import TEACHER_FILE, TeacherFile, read_teacher, write_teacher
from sysora_ml.teacher.scores import (
    TeacherError,
    requests,
    score_ticks,
    soft_target,
    surprise,
)
from sysora_ml.training import discover_runs, parse_feature
from sysora_ml.training.mlp import MlpError, blend

FEATURE = parse_feature("mem.used_percent")


class LastValue:
    def __init__(self) -> None:
        self.calls = 0

    def forecast(self, contexts: Sequence[Sequence[float]]) -> list[tuple[float, float, float]]:
        self.calls += 1
        return [(context[-1] - 1.0, context[-1], context[-1] + 1.0) for context in contexts]


def invoke(arguments: list[str]) -> tuple[int, str, str]:
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = main(arguments)
    return code, out.getvalue(), err.getvalue()


class ScoreTests(unittest.TestCase):
    def test_surprise_is_the_distance_in_spreads(self) -> None:
        self.assertAlmostEqual(surprise(13.0, 9.0, 10.0, 11.0), 1.5)
        self.assertAlmostEqual(surprise(10.0, 9.0, 10.0, 11.0), 0.0)
        self.assertGreater(surprise(1.0, 0.0, 0.0, 0.0), 100.0)

    def test_the_soft_target_is_half_at_three_spreads(self) -> None:
        self.assertEqual(soft_target(0.0), 0.0)
        self.assertAlmostEqual(soft_target(3.0), 0.5)
        self.assertLess(soft_target(100.0), 1.0)
        self.assertGreater(soft_target(4.0), soft_target(2.0))

    def test_requests_start_at_two_points_and_restart_after_a_gap(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            run = write_run(Path(directory), "run", seed=1, ticks=40, timeline=False)
            trace = load_trace(run / "trace.jsonl")
        found = requests(trace.ticks, [FEATURE], context=8, interval_ms=1_000)
        self.assertEqual(len(found), 40 - 2)
        self.assertEqual(found[0].at, START + 2 * 1_000)
        self.assertEqual(len(found[0].context), 2)
        self.assertEqual(max(len(request.context) for request in found), 8)
        gapped = [*trace.ticks[:20], *trace.ticks[25:]]
        after_gap = requests(gapped, [FEATURE], context=8, interval_ms=1_000)
        self.assertEqual(len(after_gap), (20 - 2) + (15 - 2))
        with self.assertRaises(TeacherError):
            requests(trace.ticks, [FEATURE], context=1, interval_ms=1_000)

    def test_scores_are_the_worst_surprise_of_a_round(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            run = write_run(Path(directory), "run", seed=2, ticks=60, timeline=False)
            trace = load_trace(run / "trace.jsonl")
        forecaster = LastValue()
        features = [FEATURE, parse_feature("cpu.usage_percent")]
        scores = score_ticks(
            trace.ticks, features, forecaster, context=10, interval_ms=1_000, batch=7
        )
        self.assertEqual(len(scores), 60 - 2)
        self.assertGreater(forecaster.calls, 1)
        tick = trace.ticks[30]
        values = {series.metric: value for series, value in tick.values.items()}
        previous = {series.metric: value for series, value in trace.ticks[29].values.items()}
        expected = max(
            abs(values[name] - previous[name]) / 2.0
            for name in ("mem.used_percent", "cpu.usage_percent")
        )
        self.assertAlmostEqual(scores[tick.at], expected)


class FileTests(unittest.TestCase):
    def test_a_teacher_file_round_trips(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / TEACHER_FILE
            original = TeacherFile("model", "abc", 16, ("mem.used_percent",), {5: 1.5, 2: 0.0})
            write_teacher(path, original)
            loaded = read_teacher(path)
        self.assertEqual(loaded.scores, {2: 0.0, 5: 1.5})
        self.assertEqual(loaded.context, 16)
        self.assertEqual(loaded.features, ("mem.used_percent",))

    def test_a_malformed_teacher_file_is_refused(self) -> None:
        documents = [
            "not json",
            json.dumps({"schema": 2}),
            json.dumps({"schema": 1, "features": [], "scores": [[1, -1.0]], "context": 4}),
            json.dumps({"schema": 1, "features": [], "scores": [[1, 1.0]], "context": 1}),
            json.dumps({"schema": 1, "features": [1], "scores": [], "context": 4}),
        ]
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / TEACHER_FILE
            for document in documents:
                with self.subTest(document=document):
                    path.write_text(document, encoding="utf-8")
                    with self.assertRaises(TeacherError):
                        read_teacher(path)


class BlendTests(unittest.TestCase):
    def test_no_teacher_weight_keeps_the_labels(self) -> None:
        labels = np.array([1.0, 0.0])
        weights = np.array([2.0, 0.5])
        targets, total = blend(labels, weights, np.array([0.3, 0.9]), 0.0)
        np.testing.assert_allclose(targets, labels)
        np.testing.assert_allclose(total, weights)

    def test_the_blend_is_the_weighted_mean_of_both_targets(self) -> None:
        targets, total = blend(np.array([1.0]), np.array([2.0]), np.array([0.0]), 0.5)
        np.testing.assert_allclose(total, [1.5])
        np.testing.assert_allclose(targets, [2.0 / 3.0])

    def test_a_bad_weight_or_shape_is_refused(self) -> None:
        with self.assertRaises(MlpError):
            blend(np.array([1.0]), np.array([1.0]), np.array([0.0]), 1.0)
        with self.assertRaises(MlpError):
            blend(np.array([1.0]), np.array([1.0]), np.array([0.0, 1.0]), 0.5)


class CommandTests(unittest.TestCase):
    runs: Path

    @classmethod
    def setUpClass(cls) -> None:
        directory = tempfile.TemporaryDirectory()
        cls.addClassCleanup(directory.cleanup)
        cls.runs = Path(directory.name) / "runs"
        cls.runs.mkdir()
        for index in range(6):
            write_run(cls.runs, f"run-{index}", seed=index + 40, ticks=700)

    def teach(self, arguments: list[str]) -> tuple[int, str, str]:
        parser_options = None
        original = teacher_command.teach

        def fake(options: object, factory: object = None) -> int:
            nonlocal parser_options
            parser_options = options
            return original(options, lambda _model, _revision: LastValue())  # type: ignore[arg-type]

        teacher_command.teach = fake  # type: ignore[assignment]
        try:
            return invoke(arguments)
        finally:
            teacher_command.teach = original

    def test_teach_writes_a_file_in_every_run_and_train_uses_it(self) -> None:
        code, out, err = self.teach(
            ["teach", "--runs", str(self.runs), "--feature", "mem.used_percent", "--context", "8"]
        )
        self.assertEqual(code, 0, err)
        self.assertIn("run-0: 698 scored rounds", out)
        runs = discover_runs(self.runs)
        self.assertTrue(all(run.teacher is not None for run in runs))
        with tempfile.TemporaryDirectory() as scratch:
            out_dir = Path(scratch) / "model"
            code, _, err = invoke(
                [
                    "train",
                    "--runs",
                    str(self.runs),
                    "--out",
                    str(out_dir),
                    "--id",
                    "nano-memory",
                    "--domain",
                    "memory",
                    "--license",
                    "Apache-2.0",
                    "--feature",
                    "mem.used_percent",
                    "--window",
                    "10",
                    "--label",
                    "faults",
                    "--hidden",
                    "8",
                    "--max-epochs",
                    "20",
                    "--patience",
                    "5",
                    "--teacher-weight",
                    "0.3",
                ]
            )
            self.assertEqual(code, 0, err)
            report = json.loads((out_dir / "report.json").read_text(encoding="utf-8"))
        self.assertEqual(report["training"]["teacher_weight"], 0.3)
        self.assertIn("context 8", report["training"]["teacher"])

    def test_train_reads_the_named_teacher_file(self) -> None:
        code, _, err = self.teach(
            [
                "teach",
                "--runs",
                str(self.runs),
                "--feature",
                "cpu.usage_percent",
                "--context",
                "6",
                "--name",
                "teacher-cpu.json",
            ]
        )
        self.assertEqual(code, 0, err)
        runs = discover_runs(self.runs, "teacher-cpu.json")
        self.assertTrue(all(run.teacher is not None and run.teacher.context == 6 for run in runs))
        code, _, err = invoke(
            [
                "train",
                "--runs",
                str(self.runs),
                "--out",
                str(self.runs / "never"),
                "--id",
                "x",
                "--domain",
                "memory",
                "--license",
                "Apache-2.0",
                "--feature",
                "mem.used_percent",
                "--label",
                "faults",
                "--teacher-file",
                "../teacher-cpu.json",
            ]
        )
        self.assertEqual(code, 2)
        self.assertIn("--teacher-file", err)

    def test_a_teacher_weight_out_of_range_is_refused(self) -> None:
        code, _, err = invoke(
            [
                "train",
                "--runs",
                str(self.runs),
                "--out",
                str(self.runs / "never"),
                "--id",
                "x",
                "--domain",
                "memory",
                "--license",
                "Apache-2.0",
                "--feature",
                "mem.used_percent",
                "--label",
                "faults",
                "--teacher-weight",
                "1.5",
            ]
        )
        self.assertEqual(code, 2)
        self.assertIn("--teacher-weight", err)

    def test_teach_reports_a_missing_directory(self) -> None:
        code, _, err = self.teach(
            ["teach", "--runs", "/nonexistent", "--feature", "mem.used_percent"]
        )
        self.assertEqual(code, 2)
        self.assertTrue(err.startswith("error:"))
