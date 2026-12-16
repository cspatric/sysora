import contextlib
import io
import json
import sys
import tempfile
import unittest
from collections.abc import Iterator
from pathlib import Path
from unittest import mock

from synthetic import write_run
from sysora_ml.cli import main
from sysora_ml.pack import verify

TRAINING_MODULES = frozenset(
    {"sysora_ml.training.export", "sysora_ml.training.mlp", "sysora_ml.training.train"}
)


def invoke(arguments: list[str]) -> tuple[int, str, str]:
    out = io.StringIO()
    err = io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = main(arguments)
    return code, out.getvalue(), err.getvalue()


@contextlib.contextmanager
def numpy_missing() -> Iterator[None]:
    saved = dict(sys.modules)
    for name in saved:
        if name == "numpy" or name.startswith("numpy.") or name in TRAINING_MODULES:
            del sys.modules[name]
    try:
        with mock.patch.dict(sys.modules, {"numpy": None}):
            yield
    finally:
        sys.modules.clear()
        sys.modules.update(saved)


class TrainCommandTests(unittest.TestCase):
    runs: Path

    @classmethod
    def setUpClass(cls) -> None:
        directory = tempfile.TemporaryDirectory()
        cls.addClassCleanup(directory.cleanup)
        cls.runs = Path(directory.name) / "runs"
        cls.runs.mkdir()
        for index in range(6):
            write_run(cls.runs, f"run-{index}", seed=index + 20, ticks=700)

    def setUp(self) -> None:
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.out = Path(scratch.name) / "model"

    def common(self) -> list[str]:
        return [
            "train",
            "--runs",
            str(self.runs),
            "--out",
            str(self.out),
            "--id",
            "nano-memory-ramp",
            "--domain",
            "memory",
            "--license",
            "Apache-2.0",
            "--feature",
            "mem.used_percent",
            "--feature",
            'pressure.some_avg10{resource="memory"}',
            "--window",
            "10",
            "--hidden",
            "8",
            "--max-epochs",
            "30",
            "--patience",
            "5",
            "--seed",
            "3",
        ]

    def future_level(self) -> list[str]:
        return [
            *self.common(),
            "--label",
            "future-level",
            "--target",
            "mem.used_percent",
            "--level",
            "90",
            "--horizon",
            "20s",
        ]

    def test_it_trains_and_writes_a_pack_and_a_report(self) -> None:
        code, out, err = invoke(self.future_level())
        self.assertEqual((code, err), (0, ""))
        self.assertIn("model nano-memory-ramp", out)
        self.assertIn("baseline on test, last value", out)
        self.assertIn(f"wrote {self.out / 'pack'}", out)
        self.assertEqual(verify(self.out / "pack"), [])
        report = json.loads((self.out / "report.json").read_text(encoding="utf-8"))
        self.assertEqual(report["model"]["id"], "nano-memory-ramp")
        self.assertEqual(report["model"]["window"], 10)
        self.assertEqual(len(report["data"]["runs"]), 6)
        manifest = (self.out / "pack" / "manifest.toml").read_text(encoding="utf-8")
        self.assertIn('name = "nano-memory-ramp"\nversion = "0.1.0"\n', manifest)

    def test_the_pack_can_be_named(self) -> None:
        arguments = [*self.future_level(), "--pack-name", "lab-pack", "--pack-version", "2.0.1"]
        code, _, err = invoke(arguments)
        self.assertEqual((code, err), (0, ""))
        manifest = (self.out / "pack" / "manifest.toml").read_text(encoding="utf-8")
        self.assertIn('name = "lab-pack"\nversion = "2.0.1"\n', manifest)
        self.assertEqual(verify(self.out / "pack"), [])

    def test_a_fault_timeline_can_label_the_windows(self) -> None:
        arguments = [*self.common(), "--label", "faults"]
        code, out, err = invoke(arguments)
        self.assertEqual((code, err), (0, ""))
        report = json.loads((self.out / "report.json").read_text(encoding="utf-8"))
        self.assertIn("memory", report["label_rule"])
        self.assertIn("split", out)

    def test_the_run_split_can_be_chosen(self) -> None:
        arguments = [*self.future_level(), "--validation-run", "run-0", "--test-run", "run-5"]
        code, _, err = invoke(arguments)
        self.assertEqual((code, err), (0, ""))
        report = json.loads((self.out / "report.json").read_text(encoding="utf-8"))
        splits = {run["name"]: run["split"] for run in report["data"]["runs"]}
        self.assertEqual(splits["run-0"], "validation")
        self.assertEqual(splits["run-5"], "test")
        self.assertEqual(splits["run-3"], "train")

    def test_a_future_level_rule_needs_all_its_parts(self) -> None:
        arguments = [*self.common(), "--label", "future-level", "--target", "mem.used_percent"]
        code, out, err = invoke(arguments)
        self.assertEqual(code, 2)
        self.assertEqual(out, "")
        self.assertIn("--label future-level needs --level", err)
        self.assertFalse(self.out.exists())

    def test_the_parts_of_the_other_rule_are_refused(self) -> None:
        code, _, err = invoke([*self.common(), "--label", "faults", "--level", "90"])
        self.assertEqual(code, 2)
        self.assertIn("--level belongs to --label future-level", err)
        code, _, err = invoke([*self.future_level(), "--fault-domain", "memory"])
        self.assertEqual(code, 2)
        self.assertIn("--fault-domain belongs to --label faults", err)

    def test_an_unknown_run_is_named(self) -> None:
        code, _, err = invoke([*self.future_level(), "--test-run", "nope"])
        self.assertEqual(code, 2)
        self.assertIn("unknown runs: nope", err)

    def test_the_hidden_sizes_are_checked(self) -> None:
        arguments = self.future_level()
        arguments[arguments.index("--hidden") + 1] = "wide"
        code, _, err = invoke(arguments)
        self.assertEqual(code, 2)
        self.assertIn("--hidden takes sizes", err)

    def test_a_directory_without_runs_is_an_error_and_not_a_traceback(self) -> None:
        with tempfile.TemporaryDirectory() as empty:
            arguments = self.future_level()
            arguments[arguments.index("--runs") + 1] = empty
            code, _, err = invoke(arguments)
        self.assertEqual(code, 2)
        self.assertTrue(err.startswith("error: "))

    def test_a_malformed_feature_is_an_error(self) -> None:
        arguments = self.future_level()
        arguments[arguments.index("--feature") + 1] = "pressure{resource="
        code, _, err = invoke(arguments)
        self.assertEqual(code, 2)
        self.assertTrue(err.startswith("error: "))

    def test_the_license_has_no_default(self) -> None:
        arguments = self.future_level()
        position = arguments.index("--license")
        del arguments[position : position + 2]
        err = io.StringIO()
        with contextlib.redirect_stderr(err), self.assertRaises(SystemExit) as raised:
            main(arguments)
        self.assertEqual(raised.exception.code, 2)
        self.assertIn("--license", err.getvalue())

    def test_a_domain_the_agent_does_not_know_is_refused(self) -> None:
        arguments = self.future_level()
        arguments[arguments.index("--domain") + 1] = "io"
        err = io.StringIO()
        with contextlib.redirect_stderr(err), self.assertRaises(SystemExit) as raised:
            main(arguments)
        self.assertEqual(raised.exception.code, 2)
        self.assertIn("--domain", err.getvalue())
        self.assertFalse(self.out.exists())

    def test_it_says_how_to_install_numpy_when_it_is_missing(self) -> None:
        with numpy_missing():
            code, out, err = invoke(self.future_level())
        self.assertEqual(code, 2)
        self.assertEqual(out, "")
        self.assertIn("uv sync --extra train", err)
        self.assertFalse(self.out.exists())

    def test_the_other_commands_do_not_need_numpy(self) -> None:
        with numpy_missing():
            code, out, _ = invoke(["fixture", "--out", str(self.out)])
        self.assertEqual(code, 0)
        self.assertIn("wrote", out)

    def test_the_help_lists_the_inputs(self) -> None:
        out = io.StringIO()
        with contextlib.redirect_stdout(out), self.assertRaises(SystemExit) as raised:
            main(["train", "--help"])
        self.assertEqual(raised.exception.code, 0)
        for flag in ("--runs", "--feature", "--label", "--validation-run", "--warning-rate"):
            self.assertIn(flag, out.getvalue())


if __name__ == "__main__":
    unittest.main()
