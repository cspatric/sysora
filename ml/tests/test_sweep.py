import json
import shutil
import tempfile
import tomllib
import unittest
from pathlib import Path
from typing import Any

from synthetic import write_run
from sysora_ml.network import Network
from sysora_ml.safetensors_io import loads
from sysora_ml.sweep import read_model, score
from sysora_ml.training import discover_runs
from sysora_ml.training.dataset import build_dataset
from sysora_ml.training.labels import DuringFaults
from test_train_command import invoke

MODEL = "nano-memory-ramp"


class SweepTests(unittest.TestCase):
    runs: Path
    pack: Path

    @classmethod
    def setUpClass(cls) -> None:
        directory = tempfile.TemporaryDirectory()
        cls.addClassCleanup(directory.cleanup)
        root = Path(directory.name)
        cls.runs = root / "runs"
        cls.runs.mkdir()
        for index in range(6):
            write_run(cls.runs, f"run-{index}", seed=index + 60, ticks=700)
        code, _, err = invoke(
            [
                "train",
                "--runs",
                str(cls.runs),
                "--out",
                str(root / "model"),
                "--id",
                MODEL,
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
                "--label",
                "faults",
            ]
        )
        if code != 0:
            raise AssertionError(err)
        cls.pack = root / "model" / "pack"

    def sweep(self, *extra: str) -> tuple[int, str, str]:
        return invoke(
            ["sweep", "--pack", str(self.pack), "--model", MODEL, "--runs", str(self.runs), *extra]
        )

    def test_a_higher_threshold_never_finds_more_or_raises_more_false_alarms(self) -> None:
        code, out, err = self.sweep(
            "--threshold", "0.3", "--threshold", "0.6", "--threshold", "0.95", "--format", "json"
        )
        self.assertEqual(code, 0, err)
        document = json.loads(out)
        self.assertEqual((document["model"], document["runs"]), (MODEL, 6))
        rows = document["rows"]
        self.assertEqual([row["threshold"] for row in rows], [0.3, 0.6, 0.95])
        self.assertEqual(len({row["events"] for row in rows}), 1)
        self.assertGreater(rows[0]["events"], 0)
        detected = [row["detected"] for row in rows]
        false = [row["false_episodes"] for row in rows]
        self.assertEqual(detected, sorted(detected, reverse=True))
        self.assertEqual(false, sorted(false, reverse=True))

    def test_the_text_table_has_a_row_for_each_threshold(self) -> None:
        code, out, err = self.sweep("--run", "run-0", "--run", "run-1")
        self.assertEqual(code, 0, err)
        self.assertIn(f"model {MODEL}  window 10  2 runs", out)
        self.assertIn("raised after 2 windows", out)
        thresholds = [line.split()[0] for line in out.splitlines()[4:] if line.strip()]
        self.assertEqual(
            thresholds,
            ["0.5", "0.7", "0.9", "0.95", "0.97", "0.98", "0.99", "0.995", "0.998", "0.999"],
        )

    def test_scores_match_the_reference_network(self) -> None:
        model = read_model(self.pack, MODEL)
        runs = discover_runs(self.runs)[:1]
        dataset = build_dataset(
            runs, model.features, window=model.window, rule=DuringFaults(frozenset({"memory"}))
        )
        examples = list(dataset.examples[:25])
        manifest: dict[str, Any] = tomllib.loads((self.pack / "manifest.toml").read_text())
        entry = manifest["model"][0]
        network = Network.from_tensors(
            loads((self.pack / entry["file"]).read_bytes()), entry["activations"]
        )
        for example, value in zip(examples, score(self.pack, model, examples), strict=True):
            inputs = [
                max(-10.0, min(10.0, (point - mean) / std))
                for window, mean, std in zip(example.windows, model.means, model.stds, strict=True)
                for point in window
            ]
            self.assertAlmostEqual(value, network.predict(inputs)[0], places=9)

    def test_refuses_what_it_cannot_judge(self) -> None:
        code, _, err = invoke(
            ["sweep", "--pack", str(self.pack), "--model", "other", "--runs", str(self.runs)]
        )
        self.assertEqual(code, 2)
        self.assertIn("has no model 'other'", err)
        code, _, err = self.sweep("--run", "missing")
        self.assertEqual(code, 2)
        self.assertIn("has no run missing", err)
        code, _, err = self.sweep("--threshold", "1.5")
        self.assertEqual(code, 2)
        self.assertIn("at most 1", err)
        with tempfile.TemporaryDirectory() as scratch:
            damaged = Path(scratch) / "pack"
            shutil.copytree(self.pack, damaged)
            weights = next(damaged.glob("*.safetensors"))
            weights.write_bytes(weights.read_bytes() + b"x")
            code, _, err = invoke(
                ["sweep", "--pack", str(damaged), "--model", MODEL, "--runs", str(self.runs)]
            )
        self.assertEqual(code, 2)
        self.assertIn("the digest does not match", err)


if __name__ == "__main__":
    unittest.main()
