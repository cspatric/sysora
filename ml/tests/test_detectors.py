import contextlib
import importlib.util
import io
import json
import tempfile
import unittest
from pathlib import Path
from typing import Any
from unittest import mock

from campaign import write_run
from sysora_ml.cli import main
from sysora_ml.evaluation.baselines import RobustZ, detect
from sysora_ml.evaluation.detectors import (
    BASELINES,
    CATALOG,
    IMPLEMENTED,
    INTERFACE_ONLY,
    NOT_IMPLEMENTED,
    NOT_RUN_NO_MODEL,
    REGISTRY,
    detector,
    implemented_ids,
    run_baseline,
    unavailable,
)
from sysora_ml.evaluation.metrics import EvaluationError
from sysora_ml.evaluation.timeline import read_timeline
from sysora_ml.evaluation.trace import load_trace
from sysora_ml.evaluation.window_detector import scikit_learn_available

REAL_FIND_SPEC = importlib.util.find_spec


def missing(*names: str) -> contextlib.AbstractContextManager[Any]:
    def find_spec(name: str, package: str | None = None) -> object:
        if name in names:
            return None
        return REAL_FIND_SPEC(name, package)

    return mock.patch("importlib.util.find_spec", side_effect=find_spec)


def run_cli(arguments: list[str]) -> tuple[int, str, str]:
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = main(arguments)
    return code, out.getvalue(), err.getvalue()


class CatalogTests(unittest.TestCase):
    def test_the_catalog_lists_b0_to_b7_in_order(self) -> None:
        self.assertEqual([info.id for info in CATALOG], [f"b{index}" for index in range(8)])

    def test_every_baseline_has_one_status_from_the_agreed_vocabulary(self) -> None:
        by_status: dict[str, list[str]] = {}
        for info in CATALOG:
            by_status.setdefault(info.status, []).append(info.id)
        self.assertEqual(by_status[IMPLEMENTED], ["b0", "b1", "b2", "b3", "b7"])
        self.assertEqual(by_status[INTERFACE_ONLY], ["b4", "b6"])
        self.assertEqual(by_status[NOT_IMPLEMENTED], ["b5"])
        self.assertEqual({IMPLEMENTED, INTERFACE_ONLY, NOT_IMPLEMENTED}, set(by_status))

    def test_the_agreed_status_words_are_stable(self) -> None:
        self.assertEqual(IMPLEMENTED, "implemented")
        self.assertEqual(INTERFACE_ONLY, "interface-only")
        self.assertEqual(NOT_IMPLEMENTED, "not-implemented")

    def test_baselines_with_an_interface_only_say_no_model_is_available(self) -> None:
        details = {info.id: info.detail for info in CATALOG}
        for identifier in ("b4", "b6"):
            self.assertIn(NOT_RUN_NO_MODEL, details[identifier])
        self.assertEqual(NOT_RUN_NO_MODEL, "not run: model not available on this host")
        self.assertNotIn("model not available", details["b5"])

    def test_the_implemented_ids_are_the_ones_the_registry_can_run_plus_b0(self) -> None:
        self.assertEqual(implemented_ids(), frozenset({"b0"} | set(REGISTRY)))

    def test_the_names_are_unique(self) -> None:
        names = [info.name for info in CATALOG]
        self.assertEqual(len(names), len(set(names)))


class RegistryTests(unittest.TestCase):
    def test_the_command_line_choices_are_the_registry(self) -> None:
        self.assertEqual(set(BASELINES), set(REGISTRY))
        self.assertEqual(sorted(BASELINES), ["b1", "b2", "b3", "b7"])

    def test_every_detector_carries_the_name_of_the_catalog(self) -> None:
        names = {info.id: info.name for info in CATALOG}
        for identifier, found in REGISTRY.items():
            self.assertEqual(found.id, identifier)
            self.assertEqual(found.name, names[identifier])

    def test_statistical_detectors_have_a_score_table_and_the_oracle_does_not(self) -> None:
        self.assertIsNotNone(REGISTRY["b1"].table)
        self.assertIsNotNone(REGISTRY["b2"].table)
        self.assertIsNotNone(REGISTRY["b3"].table)
        self.assertIsNone(REGISTRY["b7"].table)

    def test_an_unknown_baseline_is_an_evaluation_error(self) -> None:
        with self.assertRaises(EvaluationError) as caught:
            detector("b9")
        self.assertIn("unknown baseline", str(caught.exception))

    def test_a_baseline_that_is_only_an_interface_cannot_be_run(self) -> None:
        for identifier in ("b4", "b5", "b6"):
            with self.subTest(identifier=identifier), self.assertRaises(EvaluationError):
                detector(identifier)

    def test_numpy_is_needed_by_b2_and_b3_and_said_so(self) -> None:
        with missing("numpy"):
            self.assertIsNone(unavailable("b1"))
            self.assertIsNone(unavailable("b7"))
            for identifier in ("b2", "b3"):
                reason = unavailable(identifier)
                self.assertIsNotNone(reason)
                self.assertIn("numpy", reason or "")
                self.assertIn("uv sync --extra bench", reason or "")

    def test_scikit_learn_is_needed_by_b3_only(self) -> None:
        with missing("sklearn"):
            self.assertIsNone(unavailable("b2"))
            reason = unavailable("b3")
            self.assertIn("sklearn", reason or "")
            self.assertIn("uv sync --extra bench", reason or "")
            with self.assertRaises(EvaluationError) as caught:
                detector("b3")
            self.assertIn("cannot run", str(caught.exception))

    def test_the_availability_follows_what_is_installed(self) -> None:
        self.assertEqual(unavailable("b3") is None, scikit_learn_available())


class RunFilesCase(unittest.TestCase):
    def setUp(self) -> None:
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)
        run = write_run(self.root, "memory-1", seed=1)
        self.trace = run / "trace.jsonl"
        self.timeline = run / "timeline.toml"
        self.alerts = run / "alerts.jsonl"


class BaselineRunTests(RunFilesCase):
    def test_b1_is_the_robust_z_score_detector_unchanged(self) -> None:
        trace = load_trace(self.trace)
        timeline = read_timeline(self.timeline)
        expected = detect(trace, RobustZ()).alerts
        self.assertEqual(run_baseline("b1", trace, timeline), expected)

    def test_b2_and_the_oracle_alert_on_the_visible_fault(self) -> None:
        trace = load_trace(self.trace)
        timeline = read_timeline(self.timeline)
        for identifier in ("b2", "b7"):
            alerts = run_baseline(identifier, trace, timeline)
            with self.subTest(identifier=identifier):
                self.assertTrue(any(alert.domain == "memory" for alert in alerts))

    def test_every_baseline_is_deterministic(self) -> None:
        trace = load_trace(self.trace)
        timeline = read_timeline(self.timeline)
        for identifier in REGISTRY:
            if unavailable(identifier) is not None:
                continue
            with self.subTest(identifier=identifier):
                self.assertEqual(
                    run_baseline(identifier, trace, timeline),
                    run_baseline(identifier, trace, timeline),
                )


class CommandTests(RunFilesCase):
    def evaluate(self, baseline: str) -> tuple[int, dict[str, Any], str]:
        code, out, err = run_cli(
            [
                "evaluate",
                "--run",
                str(self.trace),
                str(self.timeline),
                "--baseline",
                baseline,
                "--format",
                "json",
            ]
        )
        return code, json.loads(out) if out else {}, err

    def test_evaluate_runs_the_seasonal_baseline(self) -> None:
        code, document, err = self.evaluate("b2")
        self.assertEqual((code, err), (0, ""))
        self.assertEqual(document["detector"], BASELINES["b2"])
        self.assertEqual(document["recall"]["value"], 1.0)

    def test_evaluate_runs_the_oracle(self) -> None:
        code, document, _ = self.evaluate("b7")
        self.assertEqual(code, 0)
        self.assertEqual(document["detector"], "oracle")
        self.assertEqual(document["recall"]["value"], 1.0)
        self.assertEqual(document["precision"]["value"], 1.0)

    def test_evaluate_still_runs_b1(self) -> None:
        code, document, _ = self.evaluate("b1")
        self.assertEqual(code, 0)
        self.assertEqual(document["detector"], BASELINES["b1"])

    def test_the_windowed_baseline_needs_scikit_learn_and_exits_with_two_without_it(self) -> None:
        with missing("sklearn"):
            code, out, err = run_cli(
                ["evaluate", "--run", str(self.trace), str(self.timeline), "--baseline", "b3"]
            )
        self.assertEqual(code, 2)
        self.assertEqual(out, "")
        self.assertIn("baseline b3 cannot run", err)
        self.assertIn("uv sync --extra bench", err)

    @unittest.skipUnless(scikit_learn_available(), "scikit-learn is not installed")
    def test_the_windowed_baseline_runs_where_scikit_learn_is_installed(self) -> None:
        code, document, _ = self.evaluate("b3")
        self.assertEqual(code, 0)
        self.assertEqual(document["detector"], BASELINES["b3"])

    def test_a_baseline_that_is_not_registered_is_refused_by_the_parser(self) -> None:
        for identifier in ("b4", "b5", "b6", "b9"):
            with (
                self.subTest(identifier=identifier),
                contextlib.redirect_stderr(io.StringIO()),
                self.assertRaises(SystemExit) as caught,
            ):
                main(
                    [
                        "evaluate",
                        "--run",
                        str(self.trace),
                        str(self.timeline),
                        "--baseline",
                        identifier,
                    ]
                )
            self.assertEqual(caught.exception.code, 2)

    def test_compare_puts_the_alerts_of_the_run_beside_a_new_baseline(self) -> None:
        code, out, err = run_cli(
            [
                "compare",
                "--run",
                str(self.trace),
                str(self.timeline),
                str(self.alerts),
                "--baseline",
                "b7",
                "--format",
                "json",
            ]
        )
        self.assertEqual((code, err), (0, ""))
        document = json.loads(out)
        self.assertIn("oracle", json.dumps(document))

    def test_compare_with_the_seasonal_baseline(self) -> None:
        code, out, err = run_cli(
            [
                "compare",
                "--run",
                str(self.trace),
                str(self.timeline),
                str(self.alerts),
                "--baseline",
                "b2",
            ]
        )
        self.assertEqual((code, err), (0, ""))
        self.assertIn(BASELINES["b2"], out)


if __name__ == "__main__":
    unittest.main()
