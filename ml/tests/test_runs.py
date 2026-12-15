import tempfile
import unittest
from pathlib import Path

from sysora_ml.training.runs import RunError, discover_runs, load_run

TRACE = (
    '{"trace":"header","schema":1,"version":"0.1.0","boot_id":"b","started_at":1000,'
    '"interval_ms":1000,"resource":{}}\n'
    '{"trace":"series","id":0,"metric":"a","unit":"ratio","kind":"gauge","labels":{}}\n'
    '{"trace":"tick","at":1000,"values":[[0,1.5]]}\n'
)
TIMELINE = """schema = 1

[tolerance]
before_seconds = 1
after_seconds = 1

[[fault]]
id = "f"
onset = 1000
end = 2000
"""


def make_run(root: Path, name: str, *, timeline: bool = False) -> None:
    directory = root / name
    directory.mkdir()
    (directory / "trace.jsonl").write_text(TRACE, encoding="utf-8")
    if timeline:
        (directory / "timeline.toml").write_text(TIMELINE, encoding="utf-8")


class RunsTests(unittest.TestCase):
    def setUp(self) -> None:
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)

    def test_every_directory_with_a_trace_is_a_run_in_name_order(self) -> None:
        make_run(self.root, "b-run")
        make_run(self.root, "a-run", timeline=True)
        runs = discover_runs(self.root)
        self.assertEqual([run.name for run in runs], ["a-run", "b-run"])
        self.assertIsNotNone(runs[0].timeline)
        self.assertIsNone(runs[1].timeline)
        self.assertEqual(len(runs[0].trace.ticks), 1)

    def test_entries_that_are_not_runs_are_skipped(self) -> None:
        make_run(self.root, "run")
        (self.root / "empty").mkdir()
        (self.root / "notes.txt").write_text("not a run", encoding="utf-8")
        self.assertEqual([run.name for run in discover_runs(self.root)], ["run"])

    def test_a_directory_without_runs_is_an_error(self) -> None:
        with self.assertRaisesRegex(RunError, "no subdirectory"):
            discover_runs(self.root)

    def test_something_that_is_not_a_directory_is_an_error(self) -> None:
        with self.assertRaisesRegex(RunError, "not a directory"):
            discover_runs(self.root / "missing")

    def test_a_run_loaded_by_hand_keeps_its_name(self) -> None:
        make_run(self.root, "one", timeline=True)
        run = load_run(
            "custom", self.root / "one" / "trace.jsonl", self.root / "one" / "timeline.toml"
        )
        self.assertEqual(run.name, "custom")
        assert run.timeline is not None
        self.assertEqual(run.timeline.faults[0].id, "f")

    def test_a_run_needs_a_name(self) -> None:
        make_run(self.root, "one")
        with self.assertRaises(RunError):
            load_run("  ", self.root / "one" / "trace.jsonl")


if __name__ == "__main__":
    unittest.main()
