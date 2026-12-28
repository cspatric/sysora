import contextlib
import copy
import datetime
import io
import json
import shutil
import tempfile
import tomllib
import unittest
from pathlib import Path
from typing import Any

from sysora_ml.cards import TraceCard, TrajectoryCard, check_data, parse_document
from sysora_ml.cli import main

FIXTURES = Path(__file__).parent / "fixtures"
TRAJECTORIES = FIXTURES / "trajectories"
UTC = datetime.UTC
MECHANISMS = {
    "memory-leak-1": ("memory_leak", "memory"),
    "memory-leak-2": ("memory_leak", "memory"),
    "cpu-burn-1": ("cpu_burn", "cpu"),
    "cpu-burn-2": ("cpu_burn", "cpu"),
}


def load(name: str) -> dict[str, Any]:
    return tomllib.loads((FIXTURES / "cards" / f"{name}.toml").read_text(encoding="utf-8"))


def trace_card(**changes: Any) -> TraceCard:
    document = load("traces")
    document.update(changes)
    card, problems = parse_document(document)
    assert isinstance(card, TraceCard), problems
    return card


def trajectory_card() -> TrajectoryCard:
    card, problems = parse_document(load("trajectories"))
    assert isinstance(card, TrajectoryCard), problems
    return card


def write_run(
    root: Path,
    name: str,
    *,
    interval_ms: int = 10_000,
    version: str = "0.1.0",
    day: int = 2,
    timeline: tuple[str, tuple[str, ...]] | None = None,
) -> None:
    directory = root / name
    directory.mkdir(parents=True)
    started = int(datetime.datetime(2026, 12, day, tzinfo=UTC).timestamp() * 1000)
    header = {
        "trace": "header",
        "schema": 1,
        "version": version,
        "boot_id": "synthetic",
        "started_at": started,
        "interval_ms": interval_ms,
        "resource": {},
    }
    (directory / "trace.jsonl").write_text(json.dumps(header) + "\n", encoding="utf-8")
    if timeline is not None:
        mechanism, domains = timeline
        listed = ", ".join(f'"{domain}"' for domain in domains)
        (directory / "timeline.toml").write_text(
            "schema = 1\n\n[tolerance]\nbefore_seconds = 10\nafter_seconds = 20\n\n"
            f'[[fault]]\nid = "f-1"\nmechanism = "{mechanism}"\nonset = 1000\nend = 5000\n'
            f"domains = [{listed}]\n",
            encoding="utf-8",
        )


def matching_runs(root: Path) -> None:
    for name in ("memory-leak-1", "memory-leak-2", "cpu-burn-1", "cpu-burn-2"):
        mechanism, domain = MECHANISMS[name]
        write_run(root, name, timeline=(mechanism, (domain,)))
    write_run(root, "none-1")
    write_run(root, "none-2")


class TraceDataTests(unittest.TestCase):
    def setUp(self) -> None:
        self._directory = tempfile.TemporaryDirectory()
        self.addCleanup(self._directory.cleanup)
        self.root = Path(self._directory.name)

    def problems(self, card: TraceCard | None = None) -> list[str]:
        return check_data(card or trace_card(), self.root)

    def test_a_directory_that_matches_the_card_has_no_problem(self) -> None:
        matching_runs(self.root)
        self.assertEqual(self.problems(), [])

    def test_a_missing_run_is_named(self) -> None:
        matching_runs(self.root)
        (self.root / "none-2" / "trace.jsonl").unlink()
        self.assertEqual(
            self.problems(),
            ["runs without a trace.jsonl in the data directory: 'none-2'"],
        )

    def test_a_run_the_card_does_not_list_is_named(self) -> None:
        matching_runs(self.root)
        write_run(self.root, "extra-run")
        self.assertEqual(
            self.problems(),
            ["runs in the data directory that the card does not list: 'extra-run'"],
        )

    def test_a_directory_that_is_not_one_is_refused(self) -> None:
        self.assertEqual(
            check_data(trace_card(), self.root / "missing"),
            [f"{self.root / 'missing'} is not a directory"],
        )

    def replace(self, name: str, **changes: Any) -> None:
        shutil.rmtree(self.root / name)
        write_run(self.root, name, **changes)

    def test_the_recording_interval_must_match(self) -> None:
        matching_runs(self.root)
        self.replace("none-1", interval_ms=1_000)
        self.assertEqual(
            self.problems(), ["run none-1 was recorded every 1000 ms, and the card says 10000 ms"]
        )

    def test_the_tool_version_must_match(self) -> None:
        matching_runs(self.root)
        self.replace("none-1", version="0.2.0")
        self.assertEqual(
            self.problems(), ["run none-1 was written by version 0.2.0, and the card says 0.1.0"]
        )

    def test_a_run_outside_the_recording_period_is_refused(self) -> None:
        matching_runs(self.root)
        self.replace("none-1", day=20)
        self.assertEqual(
            self.problems(),
            ["run none-1 started on 2026-12-20, outside the recording period of the card"],
        )

    def test_a_fault_free_run_whose_timeline_has_faults_is_refused(self) -> None:
        matching_runs(self.root)
        (self.root / "none-1" / "timeline.toml").write_text(
            (self.root / "cpu-burn-1" / "timeline.toml").read_text(encoding="utf-8"),
            encoding="utf-8",
        )
        found = self.problems()
        self.assertIn("run none-1 is fault free in the card, and its timeline has faults", found)

    def test_a_declared_fault_needs_a_timeline(self) -> None:
        matching_runs(self.root)
        (self.root / "cpu-burn-2" / "timeline.toml").unlink()
        self.assertEqual(
            self.problems(),
            ["run cpu-burn-2 has the fault cpu_burn in the card and no timeline.toml"],
        )

    def test_a_declared_fault_must_be_in_the_timeline(self) -> None:
        matching_runs(self.root)
        text = (self.root / "cpu-burn-2" / "timeline.toml").read_text(encoding="utf-8")
        (self.root / "cpu-burn-2" / "timeline.toml").write_text(
            text.replace("cpu_burn", "other_fault"), encoding="utf-8"
        )
        found = self.problems()
        self.assertIn(
            "run cpu-burn-2 has the fault cpu_burn in the card and not in its timeline", found
        )
        self.assertTrue(any("other_fault" in line for line in found))

    def test_the_domain_of_a_fault_must_match_the_timeline(self) -> None:
        matching_runs(self.root)
        text = (self.root / "cpu-burn-2" / "timeline.toml").read_text(encoding="utf-8")
        (self.root / "cpu-burn-2" / "timeline.toml").write_text(
            text.replace('domains = ["cpu"]', 'domains = ["storage"]'), encoding="utf-8"
        )
        self.assertEqual(
            self.problems(),
            ["run cpu-burn-2: the timeline does not give the domain cpu to cpu_burn"],
        )

    def test_a_timeline_without_domains_accepts_the_domain_of_the_card(self) -> None:
        matching_runs(self.root)
        text = (self.root / "cpu-burn-2" / "timeline.toml").read_text(encoding="utf-8")
        (self.root / "cpu-burn-2" / "timeline.toml").write_text(
            text.replace('domains = ["cpu"]\n', ""), encoding="utf-8"
        )
        self.assertEqual(self.problems(), [])

    def test_an_unreadable_trace_is_reported_for_its_run(self) -> None:
        matching_runs(self.root)
        (self.root / "none-1" / "trace.jsonl").write_text("not a trace\n", encoding="utf-8")
        found = self.problems()
        self.assertEqual(len(found), 1)
        self.assertTrue(found[0].startswith("run none-1: "))

    def test_an_unreadable_timeline_is_reported_for_its_run(self) -> None:
        matching_runs(self.root)
        (self.root / "cpu-burn-1" / "timeline.toml").write_text("schema = [", encoding="utf-8")
        found = self.problems()
        self.assertEqual(len(found), 1)
        self.assertTrue(found[0].startswith("run cpu-burn-1: "))


def dataset() -> list[dict[str, Any]]:
    text = (TRAJECTORIES / "dataset.jsonl").read_text(encoding="utf-8")
    return [json.loads(line) for line in text.splitlines()]


class TrajectoryDataTests(unittest.TestCase):
    def setUp(self) -> None:
        self._directory = tempfile.TemporaryDirectory()
        self.addCleanup(self._directory.cleanup)
        self.root = Path(self._directory.name)

    def write(self, documents: list[dict[str, Any]], name: str = "data.jsonl") -> None:
        (self.root / name).write_text(
            "".join(json.dumps(item) + "\n" for item in documents), encoding="utf-8"
        )

    def problems(self, documents: list[dict[str, Any]] | None = None) -> list[str]:
        self.write(dataset() if documents is None else documents)
        return check_data(trajectory_card(), self.root)

    def test_the_example_dataset_matches_the_example_card(self) -> None:
        self.assertEqual(check_data(trajectory_card(), TRAJECTORIES), [])

    def test_the_cli_cross_check_agrees(self) -> None:
        out, err = io.StringIO(), io.StringIO()
        card = str(FIXTURES / "cards" / "trajectories.toml")
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = main(["card", "validate", card, "--data", str(TRAJECTORIES)])
        self.assertEqual((code, err.getvalue()), (0, ""))
        self.assertIn("ok", out.getvalue())

    def test_a_missing_trajectory_is_found_in_every_count(self) -> None:
        found = self.problems(dataset()[:-1])
        self.assertIn("the card has 5 trajectories in the data, and the card says 6", found)
        self.assertIn("split held_out has 2 trajectories in the data, and the card says 3", found)
        self.assertIn(
            "generator 'scripted-generator' has 5 trajectories in the data, and the card says 6",
            found,
        )
        self.assertIn(
            "repository 'repo-b' has 2 trajectories in the data, and the card says 3", found
        )

    def test_a_license_that_differs_from_the_card_is_found(self) -> None:
        documents = dataset()
        documents[0]["provenance"]["repository"]["license"] = "MIT"
        self.assertEqual(
            self.problems(documents), ["trajectory 'traj-1' gives another license to 'repo-a'"]
        )

    def test_terms_that_differ_from_the_card_are_found(self) -> None:
        documents = dataset()
        documents[1]["provenance"]["producer"]["terms"] = "open-weights-permissive"
        self.assertEqual(
            self.problems(documents),
            ["trajectory 'traj-2' gives other terms to 'scripted-generator'"],
        )

    def test_a_source_that_differs_from_the_card_is_found(self) -> None:
        documents = dataset()
        documents[0]["provenance"]["incident"]["source"] = "lab"
        self.assertEqual(
            self.problems(documents), ["trajectory 'traj-1' gives another source to 'incident-1'"]
        )

    def test_a_repository_an_incident_and_a_model_the_card_does_not_know_are_found(self) -> None:
        documents = dataset()
        documents[0]["provenance"]["repository"]["id"] = "repo-z"
        documents[1]["provenance"]["incident"]["id"] = "incident-z"
        documents[2]["provenance"]["producer"]["model"] = "model-z"
        found = self.problems(documents)
        self.assertTrue(
            any(
                "repositories that the card does not declare" in line and "repo-z" in line
                for line in found
            )
        )
        self.assertTrue(
            any(
                "incidents that the card does not declare" in line and "incident-z" in line
                for line in found
            )
        )
        self.assertTrue(
            any(
                "models that the card does not declare" in line and "model-z" in line
                for line in found
            )
        )

    def test_a_repository_and_an_incident_in_different_splits_are_found(self) -> None:
        documents = dataset()
        documents[0]["provenance"]["incident"]["id"] = "incident-2"
        found = self.problems(documents)
        self.assertIn(
            "trajectory 'traj-1' has a repository and an incident in different splits", found
        )

    def test_trajectories_that_skipped_redaction_are_found(self) -> None:
        documents = dataset()
        documents[0]["redaction"]["applied"] = False
        found = self.problems(documents)
        self.assertIn("1 trajectories in the data did not go through redaction", found)

    def test_redaction_totals_must_match_the_card(self) -> None:
        documents = dataset()
        documents[0]["redaction"]["replacements"]["home-path"] = 3
        self.assertEqual(
            self.problems(documents),
            ["the data records 5 home-path replacements, and the card says 4"],
        )

    def test_a_trajectory_id_cannot_repeat_across_files(self) -> None:
        self.write(dataset())
        self.write(dataset()[:1], "more.jsonl")
        found = check_data(trajectory_card(), self.root)
        self.assertIn("more.jsonl:1: repeats the trajectory id 'traj-1'", found)

    def test_an_invalid_line_is_reported_with_its_file_and_number(self) -> None:
        self.write(dataset())
        with (self.root / "data.jsonl").open("a", encoding="utf-8") as stream:
            stream.write("{oops\n")
        found = check_data(trajectory_card(), self.root)
        self.assertTrue(any(line.startswith("data.jsonl:7: ") for line in found))

    def test_an_incident_of_the_card_that_no_trajectory_has_is_found(self) -> None:
        documents = [
            item for item in dataset() if item["provenance"]["incident"]["id"] != "incident-2"
        ]
        found = self.problems(documents)
        self.assertTrue(
            any(line.startswith("incidents of the card that no trajectory has") for line in found)
        )

    def test_a_directory_without_data_is_refused(self) -> None:
        self.assertEqual(
            check_data(trajectory_card(), self.root), [f"{self.root} has no .jsonl file"]
        )
        self.assertEqual(
            check_data(trajectory_card(), self.root / "missing"),
            [f"{self.root / 'missing'} is not a directory"],
        )

    def test_the_data_is_never_changed(self) -> None:
        before = (TRAJECTORIES / "dataset.jsonl").read_bytes()
        check_data(trajectory_card(), TRAJECTORIES)
        self.assertEqual((TRAJECTORIES / "dataset.jsonl").read_bytes(), before)

    def test_the_card_is_not_changed_by_the_check(self) -> None:
        document = load("trajectories")
        before = copy.deepcopy(document)
        parse_document(document)
        self.assertEqual(document, before)


class CommandDataTests(unittest.TestCase):
    def setUp(self) -> None:
        self._directory = tempfile.TemporaryDirectory()
        self.addCleanup(self._directory.cleanup)
        self.root = Path(self._directory.name)

    def run_command(self, *arguments: str) -> tuple[int, str, str]:
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = main(["card", "validate", *arguments])
        return code, out.getvalue(), err.getvalue()

    def test_a_matching_trace_directory_exits_zero(self) -> None:
        matching_runs(self.root)
        card = str(FIXTURES / "cards" / "traces.toml")
        code, out, err = self.run_command(card, "--data", str(self.root))
        self.assertEqual((code, err), (0, ""))
        self.assertIn("ok", out)

    def test_every_data_problem_is_a_line_and_the_exit_is_one(self) -> None:
        matching_runs(self.root)
        (self.root / "none-2" / "trace.jsonl").unlink()
        write_run(self.root, "extra-run")
        card = str(FIXTURES / "cards" / "traces.toml")
        code, out, err = self.run_command(card, "--data", str(self.root))
        self.assertEqual((code, err), (1, ""))
        lines = out.strip().splitlines()
        self.assertEqual(len(lines), 2)
        self.assertTrue(all(line.startswith(f"{card}: ") for line in lines))

    def test_a_card_with_its_own_problems_is_still_checked_against_the_data(self) -> None:
        text = (FIXTURES / "cards" / "traces.toml").read_text(encoding="utf-8")
        path = self.root / "card.toml"
        path.write_text(text.replace("run_count = 6", "run_count = 9"), encoding="utf-8")
        data = self.root / "data"
        data.mkdir()
        code, out, _ = self.run_command(str(path), "--data", str(data))
        self.assertEqual(code, 1)
        lines = out.strip().splitlines()
        self.assertEqual(len(lines), 2)
        self.assertIn("run_count is 9, and runs lists 6", lines[0])
        self.assertIn("runs without a trace.jsonl in the data directory", lines[1])

    def test_a_card_that_cannot_be_parsed_is_not_checked_against_the_data(self) -> None:
        text = (FIXTURES / "cards" / "traces.toml").read_text(encoding="utf-8")
        path = self.root / "card.toml"
        path.write_text(text.replace('kind = "traces"', 'kind = "other"'), encoding="utf-8")
        code, out, _ = self.run_command(str(path), "--data", str(self.root))
        self.assertEqual(code, 1)
        self.assertNotIn("data directory", out)


if __name__ == "__main__":
    unittest.main()
