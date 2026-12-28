import contextlib
import importlib.abc
import importlib.machinery
import io
import json
import sys
import tempfile
import unittest
from collections.abc import Iterator
from pathlib import Path
from types import ModuleType
from typing import Any
from unittest import mock

from sysora_ml.cli import main
from sysora_ml.lm.report import CARD_FILE, NOT_TRAINED, REPORT_FILE, RunOutcome
from test_lm_builders import write_workspace

HEAVY = ("torch", "transformers", "peft", "trl", "bitsandbytes", "datasets", "accelerate", "gguf")
METHODS = ("sft", "qlora", "distill", "dpo")
STAND_IN = RunOutcome(6, 2, 1.5, {"loss": 1.25}, 3.0, "stand-in", ("adapter",))


class Refuse(importlib.abc.Loader):
    def create_module(self, spec: importlib.machinery.ModuleSpec) -> None:
        return None

    def exec_module(self, module: ModuleType) -> None:
        raise ImportError(f"{module.__name__} must not be imported")


class Blocker(importlib.abc.MetaPathFinder):
    def find_spec(
        self, fullname: str, path: object = None, target: object = None
    ) -> importlib.machinery.ModuleSpec | None:
        if fullname.split(".", maxsplit=1)[0] in HEAVY:
            return importlib.machinery.ModuleSpec(fullname, Refuse())
        return None


@contextlib.contextmanager
def heavy_imports_blocked() -> Iterator[None]:
    saved = {name: module for name, module in sys.modules.items() if name.split(".")[0] in HEAVY}
    for name in saved:
        del sys.modules[name]
    blocker = Blocker()
    sys.meta_path.insert(0, blocker)
    try:
        yield
    finally:
        sys.meta_path.remove(blocker)
        sys.modules.update(saved)


def invoke(*arguments: str) -> tuple[int, str, str]:
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = main(list(arguments))
    return code, out.getvalue(), err.getvalue()


class Workspace(unittest.TestCase):
    def setUp(self) -> None:
        self.directory = tempfile.TemporaryDirectory()
        self.root = Path(self.directory.name)
        self.addCleanup(self.directory.cleanup)
        self.output = self.root / "out"

    def prepare(self, method: str = "sft", **sections: Any) -> str:
        return str(write_workspace(self.root, method, **sections))


class DryRun(Workspace):
    def test_every_method_prints_a_plan_that_says_nothing_ran(self) -> None:
        for method in METHODS:
            code, out, err = invoke("lm", method, "--config", self.prepare(method), "--dry-run")
            self.assertEqual((code, err), (0, ""), method)
            self.assertIn(f"sysora-ml lm {method}: dry run: no model was loaded", out)
            self.assertIn("no training ran", out)
            self.assertTrue(out.rstrip().endswith(NOT_TRAINED), method)

    def test_nothing_heavy_is_imported(self) -> None:
        with heavy_imports_blocked():
            for method in METHODS:
                code, _, err = invoke("lm", method, "--config", self.prepare(method), "--dry-run")
                self.assertEqual((code, err), (0, ""), method)

    def test_the_output_directory_gets_a_report_and_a_card_that_say_nothing_ran(self) -> None:
        code, _, _ = invoke(
            "lm", "sft", "--config", self.prepare(), "--dry-run", "--out", str(self.output)
        )
        self.assertEqual(code, 0)
        report = json.loads((self.output / REPORT_FILE).read_text(encoding="utf-8"))
        self.assertEqual(report["schema"], 1)
        self.assertIs(report["training_ran"], False)
        self.assertEqual(report["statement"], NOT_TRAINED)
        self.assertIsNone(report["outcome"])
        self.assertIs(report["evaluation"]["ran"], False)
        self.assertEqual(report["plan"]["steps"]["total"], 6)
        self.assertEqual(report["config"]["training"]["epochs"], 2)
        card = (self.output / CARD_FILE).read_text(encoding="utf-8")
        self.assertIn("Training ran: no.", card)
        self.assertIn(NOT_TRAINED, card)
        self.assertIn("There are none: no training ran.", card)
        self.assertIn("example-org/example-model", card)
        self.assertIn("docs/third-party-models.md", card)

    def test_existing_outputs_are_not_overwritten(self) -> None:
        config = self.prepare()
        self.output.mkdir()
        (self.output / REPORT_FILE).write_text("keep me", encoding="utf-8")
        code, out, err = invoke(
            "lm", "sft", "--config", config, "--dry-run", "--out", str(self.output)
        )
        self.assertEqual((code, out), (2, ""))
        self.assertIn("already exists", err)
        self.assertEqual((self.output / REPORT_FILE).read_text(encoding="utf-8"), "keep me")
        self.assertFalse((self.output / CARD_FILE).exists())

    def test_the_json_format_prints_the_report(self) -> None:
        code, out, _ = invoke(
            "lm", "dpo", "--config", self.prepare("dpo"), "--dry-run", "--format", "json"
        )
        self.assertEqual(code, 0)
        report = json.loads(out)
        self.assertIs(report["training_ran"], False)
        self.assertEqual(report["plan"]["examples"]["training_pairs"], 4)
        self.assertEqual(report["config"]["preference"]["loss"], "sigmoid")

    def test_a_dry_run_does_not_need_the_card(self) -> None:
        config = str(write_workspace(self.root, card=False))
        code, out, _ = invoke("lm", "sft", "--config", config, "--dry-run")
        self.assertEqual(code, 0)
        self.assertIn("not found, a real run needs it", out)

    def test_configuration_errors_exit_with_two_and_print_nothing_on_stdout(self) -> None:
        unknown = self.prepare(training={"surprise": 1})
        code, out, err = invoke("lm", "sft", "--config", unknown, "--dry-run")
        self.assertEqual((code, out), (2, ""))
        self.assertIn("error: training.surprise is not a known key", err)
        wrong = self.prepare("dpo")
        code, out, err = invoke("lm", "sft", "--config", wrong, "--dry-run")
        self.assertEqual((code, out), (2, ""))
        self.assertIn("method is dpo, and the command is sft", err)

    def test_a_missing_configuration_exits_with_two(self) -> None:
        code, out, err = invoke(
            "lm", "sft", "--config", str(self.root / "missing.toml"), "--dry-run"
        )
        self.assertEqual((code, out), (2, ""))
        self.assertIn("cannot be read", err)

    def test_data_that_fails_the_gates_exits_with_two(self) -> None:
        config = self.prepare()
        lines = (self.root / "train.jsonl").read_text(encoding="utf-8").splitlines()
        record = json.loads(lines[0])
        record["outcomes"]["verified"] = False
        record["outcomes"]["verifier_verdict"] = "none"
        lines[0] = json.dumps(record)
        (self.root / "train.jsonl").write_text("\n".join(lines) + "\n", encoding="utf-8")
        code, out, err = invoke("lm", "sft", "--config", config, "--dry-run")
        self.assertEqual((code, out), (2, ""))
        self.assertIn("poisoning 1", err)

    def test_a_subcommand_is_required(self) -> None:
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as caught:
            main(["lm"])
        self.assertEqual(caught.exception.code, 2)


class RealRun(Workspace):
    def available(self) -> Any:
        return mock.patch("sysora_ml.lm.backend.importlib.util.find_spec", return_value=object())

    def test_a_run_needs_an_output_directory(self) -> None:
        code, out, err = invoke("lm", "sft", "--config", self.prepare())
        self.assertEqual((code, out), (2, ""))
        self.assertIn("a training run needs --out DIR", err)

    def test_a_run_needs_the_card(self) -> None:
        config = str(write_workspace(self.root, card=False))
        code, _, err = invoke("lm", "sft", "--config", config, "--out", str(self.output))
        self.assertEqual(code, 2)
        self.assertIn("data.card names", err)

    def test_missing_packages_are_reported_before_anything_is_written(self) -> None:
        with mock.patch("sysora_ml.lm.backend.importlib.util.find_spec", return_value=None):
            code, out, err = invoke(
                "lm", "qlora", "--config", self.prepare("qlora"), "--out", str(self.output)
            )
        self.assertEqual((code, out), (2, ""))
        self.assertIn("torch, transformers, accelerate, peft, bitsandbytes are not installed", err)
        self.assertIn("uv sync --extra lm", err)
        self.assertFalse(self.output.exists())

    def test_existing_outputs_stop_a_run_before_it_starts(self) -> None:
        config = self.prepare()
        self.output.mkdir()
        (self.output / CARD_FILE).write_text("keep me", encoding="utf-8")
        with self.available(), mock.patch("sysora_ml.lm.torch_train.train") as train:
            code, _, err = invoke("lm", "sft", "--config", config, "--out", str(self.output))
        self.assertEqual(code, 2)
        self.assertIn("already exists", err)
        train.assert_not_called()

    def test_a_stand_in_for_the_trainer_exercises_the_reporting_path(self) -> None:
        config = self.prepare()
        with (
            self.available(),
            mock.patch("sysora_ml.lm.torch_train.train", return_value=STAND_IN) as train,
        ):
            code, out, err = invoke("lm", "sft", "--config", config, "--out", str(self.output))
        self.assertEqual((code, err), (0, ""))
        train.assert_called_once()
        self.assertEqual(train.call_args.args[0].method, "sft")
        self.assertEqual(train.call_args.args[1], self.output)
        self.assertIn("plan for a training run", out)
        self.assertIn("A training run completed on stand-in", out)
        report = json.loads((self.output / REPORT_FILE).read_text(encoding="utf-8"))
        self.assertIs(report["training_ran"], True)
        self.assertEqual(report["outcome"]["steps"], 6)
        self.assertEqual(report["outcome"]["validation"], {"loss": 1.25})
        self.assertIs(report["evaluation"]["ran"], False)
        card = (self.output / CARD_FILE).read_text(encoding="utf-8")
        self.assertIn("Training ran: yes.", card)
        self.assertIn("final training loss: 1.5000", card)
        self.assertIn("validation loss: 1.2500", card)
        self.assertNotIn("There are none", card)
        self.assertIn("No evaluation ran", card)

    def test_a_failing_trainer_leaves_no_report(self) -> None:
        config = self.prepare()
        with (
            self.available(),
            mock.patch("sysora_ml.lm.torch_train.train", side_effect=ValueError("boom")),
        ):
            code, _, err = invoke("lm", "sft", "--config", config, "--out", str(self.output))
        self.assertEqual(code, 2)
        self.assertIn("error: boom", err)
        self.assertFalse((self.output / REPORT_FILE).exists())


if __name__ == "__main__":
    unittest.main()
