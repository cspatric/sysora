import json
import tempfile
import unittest
from pathlib import Path
from typing import Any

from sysora_ml.augment import (
    AugmentError,
    Plan,
    augment_runs,
    benign_name,
    variant_name,
)
from sysora_ml.evaluation.trace import load_trace
from test_train_command import invoke

START = 1_700_000_000_000
INTERVAL = 10_000
TOTAL = 8_000_000_000.0
STALE = {"metric": "pressure.some_avg10", "labels": {"resource": "memory"}, "reason": "stale"}


def rising(base: float, peak: float, rounds: int = 120, onset: int = 50) -> list[float]:
    return [
        base if index < onset else min(peak, base + (peak - base) * (index - onset) / 40)
        for index in range(rounds)
    ]


def series(identifier: int, metric: str, labels: dict[str, str]) -> dict[str, Any]:
    return {
        "trace": "series",
        "id": identifier,
        "metric": metric,
        "unit": "percent",
        "kind": "gauge",
        "labels": labels,
    }


def write_run(root: Path, name: str, used: list[float], domain: str | None) -> Path:
    directory = root / name
    directory.mkdir(parents=True)
    lines: list[dict[str, Any]] = [
        {
            "trace": "header",
            "schema": 1,
            "version": "0.1.0",
            "boot_id": "test",
            "started_at": START,
            "resource": {},
            "interval_ms": INTERVAL,
        }
    ]
    for identifier, metric in ((0, "mem.used_percent"), (1, "mem.available_bytes")):
        lines.append(series(identifier, metric, {}))
    lines.append(series(2, "mem.total_bytes", {}))
    for index, value in enumerate(used):
        if index == 3:
            lines.append(series(3, "pressure.some_avg10", {"resource": "memory"}))
        values = [[2, TOTAL], [0, value], [1, TOTAL * (1 - value / 100)]]
        if index >= 3:
            values.append([3, 1.5])
        tick: dict[str, Any] = {"trace": "tick", "at": START + index * INTERVAL, "values": values}
        if index == 5:
            tick["interruptions"] = [STALE]
        lines.append(tick)
    text = "\n".join(json.dumps(line) for line in lines) + "\n"
    (directory / "trace.jsonl").write_text(text, encoding="utf-8")
    timeline = ["schema = 1", "", "[tolerance]", "before_seconds = 10", "after_seconds = 20"]
    if domain is not None:
        timeline += [
            "",
            "[[fault]]",
            'id = "fault-1"',
            'mechanism = "test"',
            f"onset = {START + 50 * INTERVAL}",
            f"end = {START + 90 * INTERVAL}",
            f'domains = ["{domain}"]',
        ]
    (directory / "timeline.toml").write_text("\n".join(timeline) + "\n", encoding="utf-8")
    return directory


def read(path: Path) -> list[dict[str, Any]]:
    return [json.loads(line) for line in (path / "trace.jsonl").read_text().splitlines()]


def column(lines: list[dict[str, Any]], identifier: int) -> list[float]:
    return [
        value
        for line in lines
        if line["trace"] == "tick"
        for series, value in line["values"]
        if series == identifier
    ]


class NameTests(unittest.TestCase):
    def test_the_round_stays_last(self) -> None:
        self.assertEqual(
            variant_name("vm-1-memory-leak-3", 0, 0.5), "vm-1-memory-leak-aug-v0-a05-3"
        )
        self.assertEqual(variant_name("vm-1-cpu-burn-2", 2, 1.0), "vm-1-cpu-burn-aug-v2-a10-2")
        self.assertEqual(benign_name("vm-2-none-4", 1, 12.0, 6), "vm-2-none-ben-v1-s12-r6-4")
        self.assertEqual(variant_name("run", 1, 0.25), "run-aug-v1-a025")


class AugmentTests(unittest.TestCase):
    def setUp(self) -> None:
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.source = self.root / "runs"

    def test_a_memory_fault_gets_shifted_and_scaled_copies_only(self) -> None:
        run = write_run(self.source, "vm-1-memory-leak-1", rising(20.0, 60.0), "memory")
        outcome = augment_runs(self.source, self.root / "out", Plan())
        self.assertEqual((outcome.written, outcome.skipped), (9, 0))
        names = sorted(path.name for path in (self.root / "out").iterdir())
        self.assertEqual(len(names), 9)
        self.assertFalse(any("-ben-" in name for name in names))
        original = read(run)
        for scale in (1.0, 0.5, 0.25):
            copy = read(self.root / "out" / variant_name(run.name, 0, scale))
            used = column(copy, 0)
            self.assertAlmostEqual(max(used) - min(used), 40.0 * scale)
            self.assertLessEqual(max(used), 98.0)
            for value, available in zip(used, column(copy, 1), strict=True):
                self.assertAlmostEqual(available, TOTAL * (1 - value / 100), delta=1e-3)
            self.assertEqual(column(copy, 3), column(original, 3))
            self.assertEqual([line["trace"] for line in copy], [line["trace"] for line in original])
            self.assertEqual(copy[3 + 1 + 5 + 1]["interruptions"], [STALE])
            self.assertEqual(
                (
                    self.root / "out" / variant_name(run.name, 0, scale) / "timeline.toml"
                ).read_text(),
                (run / "timeline.toml").read_text(),
            )

    def test_a_run_without_a_memory_fault_also_gets_benign_rises(self) -> None:
        run = write_run(self.source, "vm-1-cpu-burn-1", [30.0] * 120, "cpu")
        outcome = augment_runs(self.source, self.root / "out", Plan())
        self.assertEqual((outcome.written, outcome.skipped), (17, 0))
        copy = column(read(self.root / "out" / benign_name(run.name, 1, 12.0, 6)), 0)
        rise = [value - copy[0] for value in copy]
        self.assertAlmostEqual(max(rise), 12.0)
        self.assertEqual(rise, sorted(rise))
        between = [index for index, value in enumerate(rise) if 1e-9 < value < 12.0 - 1e-9]
        self.assertEqual(len(between), 5)
        self.assertTrue(20 <= between[0] - 1 < 100)
        step = column(read(self.root / "out" / benign_name(run.name, 0, 5.0, 1)), 0)
        self.assertEqual(len({round(value - step[0], 9) for value in step}), 2)

    def test_copies_that_would_pass_the_ceiling_are_skipped(self) -> None:
        write_run(self.source, "vm-1-memory-leak-1", rising(90.0, 100.0), "memory")
        outcome = augment_runs(self.source, self.root / "out", Plan())
        self.assertEqual((outcome.written, outcome.skipped), (6, 3))

    def test_the_copies_are_the_same_every_time(self) -> None:
        write_run(self.source, "vm-1-none-1", rising(40.0, 45.0), None)
        augment_runs(self.source, self.root / "first", Plan())
        augment_runs(self.source, self.root / "second", Plan())
        first = sorted((self.root / "first").rglob("*.jsonl"))
        self.assertEqual(len(first), 17)
        for path in first:
            twin = self.root / "second" / path.relative_to(self.root / "first")
            self.assertEqual(path.read_bytes(), twin.read_bytes())

    def test_refuses_a_target_that_holds_files_and_a_source_without_runs(self) -> None:
        write_run(self.source, "vm-1-none-1", [30.0] * 120, None)
        target = self.root / "out"
        target.mkdir()
        (target / "keep").write_text("x")
        with self.assertRaises(AugmentError):
            augment_runs(self.source, target, Plan())
        (self.root / "empty").mkdir()
        with self.assertRaises(AugmentError):
            augment_runs(self.root / "empty", self.root / "other", Plan())

    def test_refuses_a_plan_out_of_range(self) -> None:
        for plan in (
            Plan(copies=0),
            Plan(scales=(0.0,)),
            Plan(sizes=(-1.0,)),
            Plan(ramps=(0,)),
            Plan(ceiling=120.0),
        ):
            with self.assertRaises(AugmentError):
                plan.validate()

    def test_the_command_writes_traces_that_load(self) -> None:
        write_run(self.source, "vm-1-memory-leak-1", rising(20.0, 60.0), "memory")
        target = self.root / "out"
        arguments = ["augment", "--runs", str(self.source), "--out", str(target)]
        code, out, err = invoke([*arguments, "--copies", "1", "--scale", "1"])
        self.assertEqual(code, 0, err)
        self.assertIn("wrote 1 runs", out)
        trace = load_trace(target / variant_name("vm-1-memory-leak-1", 0, 1.0) / "trace.jsonl")
        self.assertEqual(len(trace.ticks), 120)
        code, _, err = invoke(arguments)
        self.assertEqual(code, 2)
        self.assertIn("is not empty", err)


if __name__ == "__main__":
    unittest.main()
