import contextlib
import io
import json
import tempfile
import unittest
from pathlib import Path
from typing import Any

from sysora_ml.cli import main
from sysora_ml.trajectories import DEFAULT_LIMITS, read_records
from sysora_ml.trajectories.split import find_leaks
from test_trajectories_builders import document

FIXTURE = Path(__file__).parent / "fixtures" / "trajectories" / "dataset.jsonl"
API_KEY = "sk-" + "abcdefghij0123456789ABCD"


def invoke(arguments: list[str]) -> tuple[int, str, str]:
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = main(["trajectories", *arguments])
    return code, out.getvalue(), err.getvalue()


def lines(documents: list[dict[str, Any]]) -> str:
    return "".join(json.dumps(item) + "\n" for item in documents)


def independent(count: int, **changes: Any) -> list[dict[str, Any]]:
    return [
        document(
            f"traj-{number}",
            repository=f"repo-{number}",
            incident=f"incident-{number}",
            task_id=f"task-{number}",
            task=f"Fix the parser: variant {number} of the failing test.",
            created_at=f"2026-12-{1 + number % 28:02d}T10:00:00Z",
            **changes,
        )
        for number in range(count)
    ]


class Workspace(unittest.TestCase):
    def setUp(self) -> None:
        self._directory = tempfile.TemporaryDirectory()
        self.addCleanup(self._directory.cleanup)
        self.root = Path(self._directory.name)

    def write(self, name: str, text: str) -> Path:
        path = self.root / name
        path.write_text(text, encoding="utf-8")
        return path


class ValidateTests(Workspace):
    def test_the_example_dataset_is_valid(self) -> None:
        code, out, _ = invoke(["validate", str(FIXTURE)])
        self.assertEqual(code, 0)
        self.assertIn("6 records, all valid", out)

    def test_every_bad_line_is_listed_with_its_number_and_the_exit_is_one(self) -> None:
        good = document("traj-1")
        broken = document("traj-2")
        broken["unexpected"] = 1
        path = self.write("data.jsonl", lines([good, broken]) + "{oops\n")
        code, out, _ = invoke(["validate", str(path)])
        self.assertEqual(code, 1)
        reported = out.strip().splitlines()
        self.assertEqual(len(reported), 2)
        self.assertTrue(reported[0].startswith(f"{path}:2: "))
        self.assertIn("unexpected", reported[0])
        self.assertTrue(reported[1].startswith(f"{path}:3: "))

    def test_several_files_are_all_checked(self) -> None:
        good = self.write("good.jsonl", lines([document("traj-1")]))
        bad = self.write("bad.jsonl", "{oops\n")
        code, out, _ = invoke(["validate", str(good), str(bad)])
        self.assertEqual(code, 1)
        self.assertIn(f"{good}: 1 records, all valid", out)
        self.assertIn(f"{bad}:1: ", out)

    def test_a_missing_file_is_a_usage_error(self) -> None:
        code, out, err = invoke(["validate", str(self.root / "missing.jsonl")])
        self.assertEqual((code, out), (2, ""))
        self.assertTrue(err.startswith("error: "))

    def test_the_limits_can_be_tightened_from_the_command_line(self) -> None:
        path = self.write("data.jsonl", lines([document("traj-1")]))
        code, out, _ = invoke(["validate", str(path), "--max-line-bytes", "300"])
        self.assertEqual(code, 1)
        self.assertIn("longer than 300 bytes", out)
        code, out, _ = invoke(["validate", str(path), "--max-events", "3"])
        self.assertEqual(code, 1)
        self.assertIn("events has more than 3 entries", out)
        self.assertNotIn("at least one event", out)

    def test_a_limit_below_one_is_a_usage_error(self) -> None:
        path = self.write("data.jsonl", lines([document("traj-1")]))
        code, _, err = invoke(["validate", str(path), "--max-events", "0"])
        self.assertEqual(code, 2)
        self.assertIn("max_events", err)

    def test_only_the_first_hundred_problems_are_printed(self) -> None:
        path = self.write("data.jsonl", "{oops\n" * 130)
        code, out, _ = invoke(["validate", str(path)])
        self.assertEqual(code, 1)
        self.assertEqual(len(out.strip().splitlines()), 101)
        self.assertIn("and 30 more problems", out)

    def test_validation_never_changes_the_file(self) -> None:
        before = FIXTURE.read_bytes()
        invoke(["validate", str(FIXTURE)])
        self.assertEqual(FIXTURE.read_bytes(), before)


class RedactTests(Workspace):
    def source(self) -> Path:
        item = document("traj-1", redacted=False)
        item["events"][1]["content"] = (
            f"Mail alice@example.org from 10.1.2.3 at /home/alice/app with {API_KEY}"
        )
        return self.write("raw.jsonl", lines([item, document("traj-2", redacted=False)]))

    def test_redaction_writes_a_valid_clean_file_and_reports_the_counts(self) -> None:
        source = self.source()
        target = self.root / "clean.jsonl"
        code, out, _ = invoke(["redact", str(source), str(target)])
        self.assertEqual(code, 0)
        self.assertIn("redacted 2 trajectories, 1 changed, 4 replacements", out)
        self.assertIn("email 1", out)
        self.assertIn("ip-address 1", out)
        self.assertIn("home-path 1", out)
        self.assertIn("secret 1", out)
        text = target.read_text(encoding="utf-8")
        for leaked in ("alice@", "10.1.2.3", "/home/alice", API_KEY):
            self.assertNotIn(leaked, text)
        records = read_records(target, DEFAULT_LIMITS)
        self.assertTrue(all(item.redaction.applied for item in records))
        self.assertEqual(dict(records[0].redaction.replacements)["email"], 1)

    def test_the_source_is_left_alone(self) -> None:
        source = self.source()
        before = source.read_bytes()
        invoke(["redact", str(source), str(self.root / "clean.jsonl")])
        self.assertEqual(source.read_bytes(), before)

    def test_the_output_cannot_be_the_input(self) -> None:
        source = self.source()
        code, _, err = invoke(["redact", str(source), str(source)])
        self.assertEqual(code, 2)
        self.assertIn("different file", err)

    def test_a_second_redaction_changes_nothing(self) -> None:
        source = self.source()
        once = self.root / "once.jsonl"
        twice = self.root / "twice.jsonl"
        invoke(["redact", str(source), str(once)])
        code, out, _ = invoke(["redact", str(once), str(twice)])
        self.assertEqual(code, 0)
        self.assertIn("0 changed, 0 replacements (none)", out)
        self.assertEqual(once.read_bytes(), twice.read_bytes())

    def test_an_invalid_input_is_a_usage_error_naming_the_line(self) -> None:
        source = self.write("raw.jsonl", lines([document("traj-1")]) + "{oops\n")
        code, _, err = invoke(["redact", str(source), str(self.root / "clean.jsonl")])
        self.assertEqual(code, 2)
        self.assertIn("line 2", err)

    def test_a_scan_cap_that_is_too_small_is_refused(self) -> None:
        code, _, err = invoke(
            ["redact", str(self.source()), str(self.root / "c.jsonl"), "--max-scan", "10"]
        )
        self.assertEqual(code, 2)
        self.assertIn("max_scan", err)


class GatesTests(Workspace):
    def mixed(self) -> Path:
        return self.write(
            "mixed.jsonl",
            lines(
                [
                    document("traj-1"),
                    document("traj-2", terms="hosted-forbids-training", task="Task two."),
                    document("traj-3", repository_license="GPL-3.0-only", task="Task three."),
                    document("traj-4", verified=False, verdict="none", task="Task four."),
                    document("traj-5", redacted=False, task="Task five."),
                    document("traj-6", terms="open-weights-restricted", task="Task six."),
                ]
            ),
        )

    def run_gates(self, *arguments: str) -> tuple[int, str, str, Path]:
        out_directory = self.root / "gated"
        code, out, err = invoke(
            ["gates", str(self.mixed()), "--out", str(out_directory), *arguments]
        )
        return code, out, err, out_directory

    def test_supervised_training_keeps_only_the_clean_verified_records(self) -> None:
        code, out, _, directory = self.run_gates("--purpose", "sft")
        self.assertEqual(code, 0)
        self.assertIn("purpose sft: 1 accepted, 5 rejected", out)
        accepted = read_records(directory / "accepted.jsonl", DEFAULT_LIMITS)
        self.assertEqual([item.id for item in accepted], ["traj-1"])
        report = json.loads((directory / "rejected.json").read_text(encoding="utf-8"))
        self.assertEqual(report["purpose"], "sft")
        self.assertEqual((report["accepted"], report["rejected"]), (1, 5))
        self.assertEqual(
            report["by_gate"], {"license": 1, "poisoning": 1, "privacy": 1, "terms": 2}
        )
        reasons = {item["id"]: [r["gate"] for r in item["reasons"]] for item in report["records"]}
        self.assertEqual(
            reasons,
            {
                "traj-2": ["terms"],
                "traj-3": ["license"],
                "traj-4": ["poisoning"],
                "traj-5": ["privacy"],
                "traj-6": ["terms"],
            },
        )
        self.assertTrue(all(item["reasons"][0]["reason"] for item in report["records"]))

    def test_analysis_keeps_unverified_and_restricted_records_but_never_unredacted_ones(
        self,
    ) -> None:
        code, out, _, directory = self.run_gates("--purpose", "analysis")
        self.assertEqual(code, 0)
        self.assertIn("5 accepted, 1 rejected (privacy 1)", out)
        accepted = read_records(directory / "accepted.jsonl", DEFAULT_LIMITS)
        self.assertNotIn("traj-5", [item.id for item in accepted])

    def test_restricted_terms_and_extra_licenses_can_be_allowed_on_purpose(self) -> None:
        code, out, _, directory = self.run_gates(
            "--purpose",
            "sft",
            "--allow-terms",
            "open-weights-restricted",
            "--allow-license",
            "GPL-3.0-only",
        )
        self.assertEqual(code, 0)
        self.assertIn("3 accepted, 3 rejected", out)
        accepted = read_records(directory / "accepted.jsonl", DEFAULT_LIMITS)
        self.assertEqual([item.id for item in accepted], ["traj-1", "traj-3", "traj-6"])

    def test_hosted_and_unknown_terms_cannot_be_allowed_at_all(self) -> None:
        for terms in ("hosted-forbids-training", "unknown"):
            with self.subTest(terms), contextlib.redirect_stderr(io.StringIO()):
                with self.assertRaises(SystemExit) as raised:
                    invoke(
                        [
                            "gates",
                            str(self.mixed()),
                            "--purpose",
                            "sft",
                            "--out",
                            str(self.root / "g"),
                            "--allow-terms",
                            terms,
                        ]
                    )
                self.assertEqual(raised.exception.code, 2)

    def test_held_out_references_remove_contaminated_records(self) -> None:
        references = self.write(
            "references.jsonl",
            json.dumps({"id": "benchmark-7", "text": document()["events"][1]["content"].upper()})
            + "\n",
        )
        code, out, _, directory = self.run_gates("--purpose", "sft", "--reference", str(references))
        self.assertEqual(code, 0)
        self.assertIn("contamination 1", out)
        report = json.loads((directory / "rejected.json").read_text(encoding="utf-8"))
        self.assertEqual(report["by_gate"]["contamination"], 1)
        reasons = {item["id"]: item["reasons"] for item in report["records"]}
        self.assertIn("benchmark-7", reasons["traj-1"][0]["reason"])

    def test_an_unreadable_reference_file_is_a_usage_error(self) -> None:
        references = self.write("references.jsonl", "{oops\n")
        code, _, err, _ = self.run_gates("--purpose", "sft", "--reference", str(references))
        self.assertEqual(code, 2)
        self.assertIn("not valid JSON", err)

    def test_a_purpose_is_required(self) -> None:
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as raised:
            invoke(["gates", str(self.mixed()), "--out", str(self.root / "g")])
        self.assertEqual(raised.exception.code, 2)

    def test_invalid_input_is_a_usage_error_and_writes_nothing(self) -> None:
        source = self.write("data.jsonl", "{oops\n")
        directory = self.root / "gated"
        code, _, err = invoke(["gates", str(source), "--purpose", "sft", "--out", str(directory)])
        self.assertEqual(code, 2)
        self.assertIn("line 1", err)
        self.assertFalse(directory.exists())


class SplitCommandTests(Workspace):
    def split(self, *arguments: str, count: int = 20) -> tuple[int, str, str, Path]:
        source = self.write("data.jsonl", lines(independent(count)))
        directory = self.root / "split"
        code, out, err = invoke(["split", str(source), "--out", str(directory), *arguments])
        return code, out, err, directory

    def test_the_splits_are_written_and_leak_nothing(self) -> None:
        code, out, _, directory = self.split("--seed", "1", "--held-out-fraction", "0.2")
        self.assertEqual(code, 0)
        self.assertIn("split 20 trajectories: train 16, validation 0, held_out 4", out)
        self.assertIn("no repository or incident is in two splits", out)
        train = read_records(directory / "train.jsonl", DEFAULT_LIMITS)
        held = read_records(directory / "held_out.jsonl", DEFAULT_LIMITS)
        self.assertEqual((len(train), len(held)), (16, 4))
        self.assertFalse((directory / "validation.jsonl").exists())
        self.assertEqual(find_leaks({"train": train, "held_out": held}), [])
        summary = json.loads((directory / "split.json").read_text(encoding="utf-8"))
        self.assertEqual(summary["seed"], 1)
        self.assertEqual(summary["counts"], {"train": 16, "validation": 0, "held_out": 4})
        self.assertEqual(summary["leaks"], [])

    def test_a_validation_split_is_written_when_asked_for(self) -> None:
        code, _, _, directory = self.split(
            "--seed", "2", "--held-out-fraction", "0.2", "--validation-fraction", "0.1"
        )
        self.assertEqual(code, 0)
        validation = read_records(directory / "validation.jsonl", DEFAULT_LIMITS)
        self.assertEqual(len(validation), 2)

    def test_the_same_seed_writes_the_same_files(self) -> None:
        _, _, _, first = self.split("--seed", "5", "--held-out-fraction", "0.3")
        again = self.root / "again"
        source = self.root / "data.jsonl"
        invoke(
            ["split", str(source), "--out", str(again), "--seed", "5", "--held-out-fraction", "0.3"]
        )
        for name in ("train.jsonl", "held_out.jsonl", "split.json"):
            self.assertEqual((first / name).read_bytes(), (again / name).read_bytes())

    def test_a_cutoff_forces_later_groups_into_the_held_out_split(self) -> None:
        code, out, _, directory = self.split(
            "--seed", "1", "--held-out-fraction", "0.1", "--cutoff", "2026-12-20T00:00:00Z"
        )
        self.assertEqual(code, 0)
        held = read_records(directory / "held_out.jsonl", DEFAULT_LIMITS)
        self.assertGreaterEqual(len(held), 2)
        self.assertIn("because of the cutoff", out)
        summary = json.loads((directory / "split.json").read_text(encoding="utf-8"))
        self.assertGreater(summary["forced_into_held_out_by_cutoff"], 0)
        self.assertEqual(summary["cutoff"], "2026-12-20T00:00:00Z")

    def test_a_cutoff_without_a_zone_or_that_is_not_a_time_is_a_usage_error(self) -> None:
        for cutoff in ("2026-12-20T00:00:00", "tomorrow"):
            with self.subTest(cutoff):
                code, _, err, _ = self.split(
                    "--seed", "1", "--held-out-fraction", "0.1", "--cutoff", cutoff
                )
                self.assertEqual(code, 2)
                self.assertIn("--cutoff", err)

    def test_impossible_requests_are_usage_errors_and_write_nothing(self) -> None:
        code, _, err, directory = self.split("--seed", "1", "--held-out-fraction", "0.99", count=2)
        self.assertEqual(code, 2)
        self.assertIn("too few", err)
        self.assertFalse((directory / "train.jsonl").exists())

    def test_a_fraction_that_leaves_no_room_is_a_usage_error(self) -> None:
        code, _, err, _ = self.split(
            "--seed", "1", "--held-out-fraction", "0.6", "--validation-fraction", "0.5"
        )
        self.assertEqual(code, 2)
        self.assertIn("leave room", err)

    def test_the_seed_and_the_fraction_are_required(self) -> None:
        source = self.write("data.jsonl", lines(independent(5)))
        for arguments in (["--held-out-fraction", "0.2"], ["--seed", "1"]):
            with self.subTest(arguments), contextlib.redirect_stderr(io.StringIO()):
                with self.assertRaises(SystemExit) as raised:
                    invoke(["split", str(source), "--out", str(self.root / "s"), *arguments])
                self.assertEqual(raised.exception.code, 2)


class DispatchTests(unittest.TestCase):
    def test_the_command_needs_a_subcommand(self) -> None:
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as raised:
            main(["trajectories"])
        self.assertEqual(raised.exception.code, 2)


if __name__ == "__main__":
    unittest.main()
