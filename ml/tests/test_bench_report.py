import contextlib
import io
import json
import math
import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from typing import Any

from campaign import (
    CONFIG_SHA,
    SHA,
    SUPPORT,
    TICKS,
    VERSION,
    overhead_document,
    write_campaign,
    write_run,
)
from fakeagent import finding, write_agent
from sysora_ml.bench.analysis import analyze
from sysora_ml.bench.options import Options
from sysora_ml.cli import main
from sysora_ml.evaluation.detectors import REGISTRY
from sysora_ml.evaluation.perturb import default_perturbations
from sysora_ml.evaluation.protocol import DEFAULT_FAMILY, parse_family
from sysora_ml.evaluation.window_detector import scikit_learn_available
from tracekit import START

FAST = ["--resamples", "60", "--permutations", "200", "--seed", "1"]
NO_MODEL = "not run: model not available on this host"
HEADINGS = [
    "## Scope",
    "## Runs left out",
    "## Detection, all runs pooled",
    "## Recall and delay by fault class",
    "## Fault-free runs",
    "## False alarms per day at a fixed recall",
    "## Paired comparisons",
    "## Cost",
    "## Robustness",
    "## Faults unsupported on this host",
    "## Baselines not run",
    "## Notes",
]


def run_report(arguments: list[str]) -> tuple[int, str, str]:
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = main(["report", *arguments])
    return code, out.getvalue(), err.getvalue()


def row_of(rows: list[dict[str, Any]], identifier: str) -> dict[str, Any]:
    return next(row for row in rows if row["id"] == identifier)


class Generated:
    def __init__(self, directory: Path, code: int, stdout: str, stderr: str) -> None:
        self.directory = directory
        self.code = code
        self.stdout = stdout
        self.stderr = stderr

    @property
    def text(self) -> str:
        return (self.directory / "report.md").read_text(encoding="utf-8")

    @property
    def raw(self) -> str:
        return (self.directory / "report.json").read_text(encoding="utf-8")

    @property
    def document(self) -> dict[str, Any]:
        loaded: dict[str, Any] = json.loads(self.raw)
        return loaded


def generate(campaign: Path, out: Path, *extra: str) -> Generated:
    code, stdout, stderr = run_report([str(campaign), "--out", str(out), *FAST, *extra])
    return Generated(out, code, stdout, stderr)


class StandardReportTests(unittest.TestCase):
    directory: tempfile.TemporaryDirectory[str]
    root: Path
    result: Generated

    @classmethod
    def setUpClass(cls) -> None:
        cls.directory = tempfile.TemporaryDirectory()
        cls.root = Path(cls.directory.name)
        campaign = write_campaign(cls.root)
        cls.result = generate(campaign, cls.root / "out")

    @classmethod
    def tearDownClass(cls) -> None:
        cls.directory.cleanup()

    @property
    def document(self) -> dict[str, Any]:
        return self.result.document

    @property
    def text(self) -> str:
        return self.result.text

    def test_the_command_succeeds_and_writes_both_files(self) -> None:
        self.assertEqual(self.result.code, 0)
        self.assertEqual(self.result.stderr, "")
        self.assertTrue((self.root / "out" / "report.md").is_file())
        self.assertTrue((self.root / "out" / "report.json").is_file())
        self.assertIn("report.md", self.result.stdout)
        self.assertIn("report.json", self.result.stdout)

    def test_the_digest_of_the_family_is_printed_and_in_the_report(self) -> None:
        digest = DEFAULT_FAMILY.digest()
        self.assertIn(f"family lab-baselines sha256:{digest}", self.result.stdout)
        self.assertIn(f"sha256:{digest}", self.text)
        family = self.document["comparisons"]["family"]
        self.assertEqual(family["digest"], digest)
        self.assertEqual(family["size"], 8)
        self.assertEqual(family["alpha"], 0.05)

    def test_the_scope_names_the_agent_and_every_run(self) -> None:
        scope = self.document["scope"]
        self.assertEqual(
            scope["agent"], {"version": VERSION, "sha256": SHA, "config_sha256": CONFIG_SHA}
        )
        self.assertEqual(len(scope["runs"]), 15)
        self.assertEqual(scope["faults"], 10)
        self.assertEqual(scope["hosts"], ["unit-host, kernel 7.0.0, 8 cpus, 16000 MiB"])
        self.assertEqual(scope["seed"], 1)
        self.assertEqual(scope["resamples"], 60)
        self.assertIn(SHA, self.text)
        self.assertIn(CONFIG_SHA, self.text)
        self.assertIn("`memory-growth-1`", self.text)

    def test_the_trace_hours_split_into_fault_free_and_the_rest(self) -> None:
        scope = self.document["scope"]
        self.assertAlmostEqual(scope["trace_hours"], 15 * (TICKS - 1) / 3600)
        self.assertGreater(scope["fault_free_hours"], 0)
        self.assertLess(scope["fault_free_hours"], scope["trace_hours"])

    def test_the_detectors_are_the_ones_that_can_run_here(self) -> None:
        expected = ["b0", "b1", "b2"] + (["b3"] if scikit_learn_available() else []) + ["b7"]
        self.assertEqual([row["id"] for row in self.document["detectors"]], expected)

    def test_b0_is_scored_from_the_alerts_file_of_each_run(self) -> None:
        row = row_of(self.document["detectors"], "b0")
        self.assertEqual(row["runs"], 15)
        self.assertEqual((row["faults"], row["detected"]), (10, 10))
        self.assertEqual((row["alerts"], row["relevant"]), (25, 10))
        self.assertEqual(row["recall"]["value"], 1.0)
        self.assertAlmostEqual(row["precision"]["value"], 10 / 25)
        self.assertEqual(row["median_delay_seconds"]["value"], 4.0)
        self.assertIsNotNone(row["recall"]["interval"])

    def test_the_oracle_detects_every_fault_with_no_false_alarm(self) -> None:
        row = row_of(self.document["detectors"], "b7")
        self.assertEqual((row["faults"], row["detected"]), (10, 10))
        self.assertEqual(row["precision"]["value"], 1.0)
        self.assertEqual(row["false_alarms_per_day"]["value"], 0.0)
        self.assertEqual(row["median_delay_seconds"]["value"], 0.0)

    def test_the_statistical_baselines_find_the_visible_faults_and_stay_quiet(self) -> None:
        for identifier in ("b1", "b2"):
            row = row_of(self.document["detectors"], identifier)
            with self.subTest(identifier=identifier):
                self.assertEqual((row["faults"], row["detected"]), (10, 10))
                self.assertEqual(row["false_alarms_per_day"]["value"], 0.0)

    def test_false_alarms_and_flapping_come_from_the_fault_free_runs(self) -> None:
        section = self.document["fault_free"]
        self.assertEqual(section["runs"], [f"quiet-{index}" for index in range(1, 6)])
        zero = row_of(section["rows"], "b0")
        self.assertEqual(zero["alerts"], 12)
        self.assertEqual(zero["closes"], 12)
        hours = 5 * (TICKS - 1) / 3600
        self.assertAlmostEqual(zero["opens_per_hour"]["value"], 12 / hours)
        self.assertAlmostEqual(zero["reopens_per_hour"]["value"], 5 / hours)
        quiet = row_of(section["rows"], "b1")
        self.assertEqual(quiet["alerts"], 0)
        self.assertEqual(quiet["opens_per_hour"]["value"], 0.0)
        self.assertIsNone(quiet["closes"])

    def test_recall_is_reported_per_fault_class(self) -> None:
        classes = {section["mechanism"]: section["rows"] for section in self.document["mechanisms"]}
        self.assertEqual(sorted(classes), ["cpu_saturation", "memory_growth"])
        for rows in classes.values():
            zero = row_of(rows, "b0")
            self.assertEqual((zero["runs"], zero["faults"], zero["detected"]), (5, 5, 5))
            self.assertEqual(zero["recall"]["value"], 1.0)
        self.assertIn("### cpu_saturation", self.text)
        self.assertIn("### memory_growth", self.text)

    def test_the_rules_of_the_agent_have_one_operating_point_and_the_others_a_sweep(self) -> None:
        rows = self.document["operating"]["rows"]
        zero = row_of(rows, "b0")
        self.assertEqual(zero["kind"], "single")
        self.assertIn("no threshold to sweep", zero["label"])
        self.assertTrue(all(point["reached"] for point in zero["points"]))
        self.assertTrue(all(point["threshold"] is None for point in zero["points"]))
        sweep = row_of(rows, "b1")
        self.assertEqual(sweep["kind"], "sweep")
        self.assertGreater(sweep["thresholds"], 2)
        self.assertEqual(row_of(rows, "b7")["kind"], "none")

    def test_the_operating_targets_are_the_defaults_and_the_recall_of_b0(self) -> None:
        targets = self.document["operating"]["targets"]
        self.assertEqual(targets, ["recall 0.50", "recall 0.80", "the recall of B0, 1.000"])

    def test_the_comparisons_follow_the_family_declared_in_advance(self) -> None:
        outcomes = self.document["comparisons"]["outcomes"]
        declared = [(item.first, item.second, item.metric) for item in DEFAULT_FAMILY.comparisons]
        found = [(item["first"], item["second"], item["metric"]) for item in outcomes]
        self.assertEqual(found, declared)
        for item in outcomes:
            if item["p_value"] is None:
                self.assertIsNone(item["holm_adjusted"])
                self.assertIn("b3", {item["first"], item["second"]})
                continue
            self.assertGreaterEqual(item["holm_adjusted"], item["p_value"])
            self.assertLessEqual(item["holm_adjusted"], 1.0)

    def test_a_comparison_with_a_missing_detector_keeps_its_place_in_the_family(self) -> None:
        if scikit_learn_available():
            self.skipTest("b3 is available, so no comparison is missing")
        skipped = [
            item for item in self.document["comparisons"]["outcomes"] if item["p_value"] is None
        ]
        self.assertEqual(len(skipped), 2)
        self.assertEqual(self.document["comparisons"]["family"]["size"], 8)
        self.assertIn("b3 was not run, so the comparison is not made", self.text)

    def test_the_cost_of_the_agent_comes_from_the_manifest_of_each_run(self) -> None:
        rows = {row["scenario"]: row for row in self.document["cost"]["runs"]}
        self.assertEqual(sorted(rows), ["cpu-saturation", "memory-growth", "quiet"])
        memory = rows["memory-growth"]
        seeds = (1, 2, 3, 4, 5)
        cpu = sum(1.0 + seed % 3 * 0.1 for seed in seeds) / len(seeds) / 240 * 100
        self.assertEqual(memory["runs"], 5)
        self.assertAlmostEqual(memory["cpu_percent"]["value"], cpu)
        self.assertAlmostEqual(
            memory["peak_rss_kib"]["value"], sum(6000 + seed * 10 for seed in seeds) / 5
        )
        self.assertAlmostEqual(
            memory["written_bytes_per_second"]["value"],
            sum((200_000 + seed) / 240 for seed in seeds) / 5,
        )
        self.assertEqual(memory["threads_max"], 10.0)

    def test_the_cost_of_the_agent_is_also_read_from_its_own_series(self) -> None:
        rows = {row["metric"]: row for row in self.document["cost"]["agent_series"]}
        self.assertEqual(rows["agent.cpu_percent"]["runs"], 15)
        self.assertAlmostEqual(rows["agent.cpu_percent"]["mean"]["value"], 0.5, places=1)
        self.assertEqual(rows["agent.threads"]["mean"]["value"], 10.0)
        missing = rows["agent.open_files"]
        self.assertEqual(missing["runs"], 0)
        self.assertIsNone(missing["mean"]["value"])
        self.assertEqual(missing["mean"]["reason"], "no trace carries this series")
        self.assertIn("unavailable (no trace carries this series)", self.text)

    def test_the_compute_of_each_baseline_is_counted_and_not_timed(self) -> None:
        rows = {row["id"]: row for row in self.document["cost"]["baselines"]}
        self.assertIn("replay of the agent", rows["b0"]["note"])
        self.assertIsNone(rows["b0"]["readings"])
        self.assertIn("timeline", rows["b7"]["note"])
        self.assertGreater(rows["b1"]["readings"], 0)
        self.assertGreater(rows["b2"]["series_judged"], 0)
        for row in rows.values():
            self.assertIsNone(row["seconds_per_trace_hour"])
        self.assertFalse(self.document["cost"]["timing"])
        self.assertIn("byte-for-byte", self.text)

    def test_the_overhead_experiment_is_not_reported_without_its_file(self) -> None:
        overhead = self.document["cost"]["overhead"]
        self.assertFalse(overhead["given"])
        self.assertIn("Not reported: no overhead.json was given", self.text)

    def test_robustness_is_not_run_unless_it_is_asked_for(self) -> None:
        self.assertFalse(self.document["robustness"]["requested"])
        self.assertIn("Not run: not requested, pass --robustness", self.text)

    def test_unsupported_faults_are_not_invented_when_no_file_is_given(self) -> None:
        support = self.document["support"]
        self.assertFalse(support["given"])
        self.assertIn("no support.json was given", self.text)

    def test_the_baselines_that_were_not_run_say_so_in_the_agreed_words(self) -> None:
        lines = {item["id"]: item for item in self.document["not_run"]}
        self.assertTrue({"b4", "b5", "b6"} <= set(lines))
        for identifier in ("b4", "b6"):
            self.assertIn(NO_MODEL, lines[identifier]["text"])
            self.assertEqual(lines[identifier]["status"], "interface-only")
        self.assertNotIn("model not available", lines["b5"]["text"])
        self.assertEqual(lines["b5"]["status"], "not-implemented")
        self.assertEqual(self.text.count(NO_MODEL), 2)
        self.assertIn("**B4**", self.text)
        self.assertIn("**B5**", self.text)
        self.assertIn("**B6**", self.text)

    def test_every_baseline_is_either_in_the_tables_or_in_the_not_run_list(self) -> None:
        run = {row["id"] for row in self.document["detectors"]}
        left = {item["id"] for item in self.document["not_run"]}
        self.assertEqual(run | left, {f"b{index}" for index in range(8)})
        self.assertFalse(run & left)

    def test_b3_is_run_only_where_scikit_learn_is_installed(self) -> None:
        lines = {item["id"]: item for item in self.document["not_run"]}
        if scikit_learn_available():
            self.assertNotIn("b3", lines)
        else:
            self.assertEqual(lines["b3"]["status"], "unavailable")
            self.assertIn("uv sync --extra bench", lines["b3"]["text"])
            self.assertTrue(lines["b3"]["text"].startswith("not run"))

    def test_the_notes_say_b2_is_a_robust_trend_on_short_runs(self) -> None:
        notes = " ".join(self.document["notes"])
        self.assertIn("B2 judged", notes)
        self.assertIn("robust trend", notes)
        self.assertIn("used a seasonal component on 0 of them", notes)

    def test_the_sections_come_in_a_fixed_order(self) -> None:
        positions = [self.text.index(heading) for heading in HEADINGS]
        self.assertEqual(positions, sorted(positions))

    def test_the_report_holds_no_timestamp_and_no_path_of_the_machine(self) -> None:
        for content in (self.text, self.result.raw):
            self.assertNotIn(str(self.root), content)
            self.assertIsNone(re.search(r"\d{4}-\d{2}-\d{2}", content))
            self.assertIsNone(re.search(r"\d{2}:\d{2}:\d{2}", content))
        self.assertNotIn(str(START), self.result.raw)

    def test_the_json_is_sorted_indented_and_ends_with_a_newline(self) -> None:
        raw = self.result.raw
        self.assertTrue(raw.endswith("}\n"))
        self.assertEqual(raw, json.dumps(json.loads(raw), indent=2, sort_keys=True) + "\n")
        self.assertEqual(self.document["schema"], 1)

    def test_no_number_of_the_json_is_not_finite(self) -> None:
        self.assertNotIn("NaN", self.result.raw)
        self.assertNotIn("Infinity", self.result.raw)

    def test_no_run_is_left_out_and_none_is_flagged(self) -> None:
        self.assertEqual(self.document["ignored_runs"], [])
        self.assertEqual(self.document["unreliable_runs"]["runs"], [])
        self.assertIn("No run was ignored", self.text)
        self.assertIn("No run was recorded on a host marked unreliable", self.text)

    def test_every_interval_of_the_json_holds_the_value_between_its_ends(self) -> None:
        def walk(node: Any) -> None:
            if isinstance(node, dict):
                interval = node.get("interval")
                value = node.get("value")
                if isinstance(interval, dict) and value is not None:
                    self.assertLessEqual(interval["low"] - 1e-9, value)
                    self.assertLessEqual(value, interval["high"] + 1e-9)
                for child in node.values():
                    walk(child)
            elif isinstance(node, list):
                for child in node:
                    walk(child)

        walk(self.document)
        self.assertTrue(math.isfinite(self.document["scope"]["trace_hours"]))


class ReproducibilityTests(unittest.TestCase):
    def setUp(self) -> None:
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)

    def command(self, campaign: Path, out: Path, hash_seed: str) -> None:
        environment = {**os.environ, "PYTHONHASHSEED": hash_seed}
        done = subprocess.run(
            [sys.executable, "-m", "sysora_ml", "report", str(campaign), "--out", str(out), *FAST],
            capture_output=True,
            text=True,
            check=False,
            env=environment,
            timeout=300,
        )
        self.assertEqual(done.returncode, 0, done.stderr)

    def test_the_same_runs_give_the_same_bytes_under_any_hash_seed_and_any_path(self) -> None:
        first = write_campaign(self.root / "one", per_class=2)
        second = write_campaign(self.root / "elsewhere" / "two", per_class=2)
        self.command(first, self.root / "out-1", "1")
        self.command(second, self.root / "out-2", "2")
        for name in ("report.md", "report.json"):
            left = (self.root / "out-1" / name).read_bytes()
            right = (self.root / "out-2" / name).read_bytes()
            self.assertEqual(left, right, name)

    def test_another_seed_changes_the_intervals_and_says_which_seed_it_used(self) -> None:
        write_campaign(self.root, per_class=5)
        documents = []
        for seed in (1, 9):
            options = Options(seed=seed, resamples=60, permutations=50)
            documents.append(analyze(self.root / "campaign", options, [REGISTRY["b1"]]))
        self.assertEqual([item["scope"]["seed"] for item in documents], [1, 9])
        zero = [row_of(item["detectors"], "b0")["precision"]["interval"] for item in documents]
        self.assertNotEqual(zero[0], zero[1])


class RefusalTests(unittest.TestCase):
    def setUp(self) -> None:
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)
        self.campaign = self.root / "campaign"
        self.campaign.mkdir()
        for index in range(1, 4):
            write_run(self.campaign, f"run-{index}", seed=index)
        self.out = self.root / "out"

    def refuse(self) -> str:
        result = generate(self.campaign, self.out)
        self.assertEqual(result.code, 2)
        self.assertEqual(result.stdout, "")
        self.assertFalse((self.out / "report.md").exists())
        self.assertFalse((self.out / "report.json").exists())
        self.assertTrue(result.stderr.startswith("error: "))
        return result.stderr

    def test_runs_with_different_agent_versions_are_refused(self) -> None:
        write_run(self.campaign, "run-4", seed=4, version="9.9.9")
        message = self.refuse()
        self.assertIn("agent.version differs", message)
        self.assertIn("run-4", message)
        self.assertIn("run-1, run-2, run-3", message)

    def test_runs_with_different_binaries_are_refused(self) -> None:
        write_run(self.campaign, "run-4", seed=4, sha="c" * 64)
        message = self.refuse()
        self.assertIn("agent.sha256 differs", message)
        self.assertIn("run-4", message)

    def test_runs_with_different_configurations_are_refused(self) -> None:
        write_run(self.campaign, "run-4", seed=4, config_sha="d" * 64)
        message = self.refuse()
        self.assertIn("agent.config_sha256 differs", message)
        self.assertIn("run-4", message)

    def test_a_run_without_a_manifest_is_refused(self) -> None:
        write_run(self.campaign, "run-4", seed=4, manifest=False)
        message = self.refuse()
        self.assertIn("run-4", message)
        self.assertIn("run.toml", message)

    def test_a_directory_with_no_complete_run_is_refused(self) -> None:
        for path in self.campaign.iterdir():
            manifest = path / "run.toml"
            manifest.write_text(
                manifest.read_text(encoding="utf-8").replace(
                    'status = "complete"', 'status = "failed"'
                ),
                encoding="utf-8",
            )
        self.assertIn("no complete run", self.refuse())

    def test_a_run_that_is_not_complete_does_not_count_for_the_comparison(self) -> None:
        write_run(self.campaign, "run-4", seed=4, version="9.9.9", status="interrupted")
        result = generate(self.campaign, self.out)
        self.assertEqual(result.code, 0, result.stderr)

    def test_a_directory_that_does_not_exist_is_refused(self) -> None:
        self.campaign = self.root / "absent"
        self.assertIn("not a directory", self.refuse())

    def test_a_recall_above_one_is_refused(self) -> None:
        result = generate(self.campaign, self.out, "--recall", "1.5")
        self.assertEqual(result.code, 2)
        self.assertIn("recall", result.stderr)

    def test_a_family_that_cannot_be_read_is_refused(self) -> None:
        family = self.root / "family.toml"
        family.write_text('schema = 9\nname = "x"\n', encoding="utf-8")
        result = generate(self.campaign, self.out, "--family", str(family))
        self.assertEqual(result.code, 2)
        self.assertIn("schema", result.stderr)

    def test_an_input_file_that_cannot_be_read_is_refused(self) -> None:
        bad = self.root / "overhead.json"
        bad.write_text("{", encoding="utf-8")
        result = generate(self.campaign, self.out, "--overhead", str(bad))
        self.assertEqual(result.code, 2)
        self.assertIn("overhead.json", result.stderr)

    def test_a_trace_that_cannot_be_read_is_refused_with_the_run_name(self) -> None:
        (self.campaign / "run-2" / "trace.jsonl").write_text("not a trace\n", encoding="utf-8")
        self.assertIn("run-2", self.refuse())

    def test_non_positive_resamples_are_refused(self) -> None:
        code, _, err = run_report([str(self.campaign), "--out", str(self.out), "--resamples", "0"])
        self.assertEqual(code, 2)
        self.assertIn("positive", err)


class LeftOutTests(unittest.TestCase):
    kept: Generated
    excluded: Generated
    directory: tempfile.TemporaryDirectory[str]

    @classmethod
    def setUpClass(cls) -> None:
        cls.directory = tempfile.TemporaryDirectory()
        root = Path(cls.directory.name)
        campaign = root / "campaign"
        campaign.mkdir()
        write_run(campaign, "good-1", seed=1)
        write_run(campaign, "good-2", seed=2, mechanism="cpu_saturation")
        write_run(campaign, "quiet-1", seed=3, kind="fault-free", scenario="quiet")
        write_run(campaign, "cut", seed=4, status="interrupted")
        write_run(campaign, "broken", seed=5, status="failed")
        write_run(campaign, "noisy-host", seed=6, reliable=False, mechanism="cpu_saturation")
        cls.kept = generate(campaign, root / "kept")
        cls.excluded = generate(campaign, root / "excluded", "--exclude-unreliable")

    @classmethod
    def tearDownClass(cls) -> None:
        cls.directory.cleanup()

    def test_runs_that_are_not_complete_are_ignored_and_listed(self) -> None:
        self.assertEqual(self.kept.code, 0, self.kept.stderr)
        document = self.kept.document
        listed = {item["name"]: item["status"] for item in document["ignored_runs"]}
        self.assertEqual(listed, {"broken": "failed", "cut": "interrupted"})
        names = {run["name"] for run in document["scope"]["runs"]}
        self.assertEqual(names, {"good-1", "good-2", "quiet-1", "noisy-host"})
        self.assertIn("`broken`: failed", self.kept.text)
        self.assertIn("`cut`: interrupted", self.kept.text)

    def test_a_run_on_an_unreliable_host_is_flagged_and_kept_by_default(self) -> None:
        unreliable = self.kept.document["unreliable_runs"]
        self.assertFalse(unreliable["excluded"])
        self.assertEqual([item["name"] for item in unreliable["runs"]], ["noisy-host"])
        self.assertEqual(unreliable["runs"][0]["reasons"], ["the load average was above the limit"])
        self.assertIn("included and flagged", self.kept.text)
        self.assertIn("the load average was above the limit", self.kept.text)
        flags = {run["name"]: run["reliable"] for run in self.kept.document["scope"]["runs"]}
        self.assertFalse(flags["noisy-host"])
        self.assertTrue(flags["good-1"])

    def test_a_run_on_an_unreliable_host_can_be_excluded(self) -> None:
        self.assertEqual(self.excluded.code, 0, self.excluded.stderr)
        names = {run["name"] for run in self.excluded.document["scope"]["runs"]}
        self.assertEqual(names, {"good-1", "good-2", "quiet-1"})
        self.assertTrue(self.excluded.document["unreliable_runs"]["excluded"])
        self.assertIn("excluded", self.excluded.text)

    def test_the_excluded_run_is_still_named_so_nobody_wonders_where_it_went(self) -> None:
        names = [item["name"] for item in self.excluded.document["unreliable_runs"]["runs"]]
        self.assertEqual(names, ["noisy-host"])
        self.assertIn("`noisy-host`", self.excluded.text)


class FewRunsTests(unittest.TestCase):
    result: Generated
    directory: tempfile.TemporaryDirectory[str]

    @classmethod
    def setUpClass(cls) -> None:
        cls.directory = tempfile.TemporaryDirectory()
        root = Path(cls.directory.name)
        cls.result = generate(write_campaign(root, per_class=1), root / "out")

    @classmethod
    def tearDownClass(cls) -> None:
        cls.directory.cleanup()

    def test_fewer_than_five_runs_give_values_and_no_intervals(self) -> None:
        self.assertEqual(self.result.code, 0, self.result.stderr)
        row = row_of(self.result.document["detectors"], "b0")
        self.assertIsNotNone(row["recall"]["value"])
        self.assertIsNone(row["recall"]["interval"])
        self.assertIn("an interval needs at least 5 runs and there are 3", row["recall"]["reason"])
        self.assertIn("no interval: an interval needs at least 5 runs", self.result.text)

    def test_the_permutation_test_states_the_five_runs_rule(self) -> None:
        outcomes = self.result.document["comparisons"]["outcomes"]
        self.assertTrue(all(item["p_value"] is None for item in outcomes))
        reasons = {item["reason"] for item in outcomes if "was not run" not in item["reason"]}
        self.assertEqual(reasons, {"at least 5 runs per condition are required and there are 3"})
        self.assertIn(
            "not tested: at least 5 runs per condition are required and there are 3",
            self.result.text,
        )
        self.assertEqual(self.result.document["comparisons"]["family"]["size"], 8)

    def test_no_comparison_is_called_significant_without_a_test(self) -> None:
        outcomes = self.result.document["comparisons"]["outcomes"]
        self.assertTrue(all(item["holm_adjusted"] is None for item in outcomes))
        self.assertNotIn("| reject |", self.result.text)


class UnreachableRecallTests(unittest.TestCase):
    result: Generated
    directory: tempfile.TemporaryDirectory[str]

    @classmethod
    def setUpClass(cls) -> None:
        cls.directory = tempfile.TemporaryDirectory()
        root = Path(cls.directory.name)
        campaign = root / "campaign"
        campaign.mkdir()
        for index in range(1, 5):
            write_run(campaign, f"seen-{index}", seed=index)
        write_run(campaign, "hidden", seed=5, visible=False, domain="storage")
        for index in range(1, 6):
            write_run(
                campaign, f"quiet-{index}", seed=10 + index, kind="fault-free", scenario="quiet"
            )
        cls.result = generate(campaign, root / "out", "--recall", "0.5", "--recall", "1.0")

    @classmethod
    def tearDownClass(cls) -> None:
        cls.directory.cleanup()

    def operating(self, identifier: str) -> dict[str, dict[str, Any]]:
        row = row_of(self.result.document["operating"]["rows"], identifier)
        return {str(point["target"]): point for point in row["points"]}

    def test_a_fault_in_a_domain_nothing_measures_makes_the_recall_unreachable(self) -> None:
        self.assertEqual(self.result.code, 0, self.result.stderr)
        points = self.operating("b1")
        self.assertTrue(points["0.5"]["reached"])
        full = points["1.0"]
        self.assertFalse(full["reached"])
        self.assertIsNone(full["threshold"])
        self.assertAlmostEqual(full["best_recall"], 0.8)
        self.assertIn("recall not reachable", self.result.text)
        self.assertIn("the highest recall any threshold gives is 0.800", self.result.text)

    def test_the_value_is_never_a_zero_for_a_recall_that_cannot_be_reached(self) -> None:
        full = self.operating("b1")["1.0"]
        self.assertIsNone(full["false_alarms_per_day"]["value"])
        self.assertIn("not reachable", full["false_alarms_per_day"]["reason"])
        self.assertIn("not reachable", full["reason"])

    def test_the_single_point_of_the_agent_rules_is_checked_against_the_same_targets(self) -> None:
        points = self.operating("b0")
        self.assertTrue(points["0.5"]["reached"])
        self.assertIsNone(points["0.5"]["threshold"])
        self.assertFalse(points["1.0"]["reached"])
        self.assertIn("recall not reachable", points["1.0"]["reason"])
        self.assertIn("0.800", points["1.0"]["reason"])
        self.assertIn("the recall of B0, 0.800", self.result.document["operating"]["targets"])

    def test_the_detection_table_still_counts_the_missed_fault(self) -> None:
        for identifier in ("b0", "b1", "b2", "b7"):
            row = row_of(self.result.document["detectors"], identifier)
            with self.subTest(identifier=identifier):
                self.assertEqual(row["faults"], 5)
                if identifier != "b7":
                    self.assertEqual(row["detected"], 4)


class OptionsTests(unittest.TestCase):
    result: Generated
    directory: tempfile.TemporaryDirectory[str]
    root: Path
    family: Path
    calls: Path

    @classmethod
    def setUpClass(cls) -> None:
        cls.directory = tempfile.TemporaryDirectory()
        cls.root = Path(cls.directory.name)
        campaign = write_campaign(cls.root, per_class=1)
        support = cls.root / "given-support.json"
        support.write_text(json.dumps(SUPPORT), encoding="utf-8")
        overhead = cls.root / "overhead.json"
        overhead.write_text(json.dumps(overhead_document()), encoding="utf-8")
        cls.family = cls.root / "family.toml"
        cls.family.write_text(
            'schema = 1\nname = "my-family"\nalpha = 0.1\n\n'
            '[[comparison]]\nfirst = "b1"\nsecond = "b7"\nmetric = "recall"\n\n'
            '[[comparison]]\nfirst = "b0"\nsecond = "b7"\nmetric = "precision"\n',
            encoding="utf-8",
        )
        cls.calls = cls.root / "calls.jsonl"
        agent = write_agent(cls.root / "agent", log=cls.calls)
        cls.result = generate(
            campaign,
            cls.root / "out",
            "--support",
            str(support),
            "--overhead",
            str(overhead),
            "--family",
            str(cls.family),
            "--recall",
            "0.9",
            "--recall",
            "0.99",
            "--timing",
            "--sysora",
            str(agent),
        )

    @classmethod
    def tearDownClass(cls) -> None:
        cls.directory.cleanup()

    def test_the_command_succeeds(self) -> None:
        self.assertEqual(self.result.code, 0, self.result.stderr)

    def test_unsupported_faults_are_listed_with_their_reason(self) -> None:
        support = self.result.document["support"]
        self.assertTrue(support["given"])
        self.assertEqual((support["supported"], support["total"]), (1, 2))
        self.assertEqual(support["unsupported"][0]["id"], "io-limit")
        self.assertIn(
            "- `io-limit` (io_limit): the io controller is not delegated to the user manager",
            self.result.text,
        )
        self.assertIn("1 of 2 faults of the catalog run on this host", self.result.text)

    def test_the_overhead_scenarios_are_reported(self) -> None:
        overhead = self.result.document["cost"]["overhead"]
        self.assertTrue(overhead["given"])
        self.assertEqual([item["name"] for item in overhead["scenarios"]], ["idle"])
        self.assertIsNone(overhead["note"])
        self.assertIn(
            "| idle | 10 | 9 | 0.35 [0.30, 0.40] | 6300 [6200, 6400] | unavailable |",
            self.result.text,
        )

    def test_the_family_comes_from_the_file_and_its_digest_is_printed(self) -> None:
        family = parse_family(self.family.read_text(encoding="utf-8"))
        shown = self.result.document["comparisons"]["family"]
        self.assertEqual(shown["name"], "my-family")
        self.assertEqual(shown["size"], 2)
        self.assertEqual(shown["alpha"], 0.1)
        self.assertEqual(shown["digest"], family.digest())
        self.assertNotEqual(shown["digest"], DEFAULT_FAMILY.digest())
        self.assertIn(f"family my-family sha256:{family.digest()}", self.result.stdout)
        self.assertEqual(len(self.result.document["comparisons"]["outcomes"]), 2)

    def test_the_recalls_asked_for_replace_the_defaults(self) -> None:
        targets = self.result.document["operating"]["targets"]
        self.assertEqual(targets[:2], ["recall 0.90", "recall 0.99"])
        self.assertNotIn("recall 0.50", targets)

    def test_timing_marks_the_report_as_not_reproducible(self) -> None:
        self.assertTrue(self.result.document["cost"]["timing"])
        rows = {row["id"]: row for row in self.result.document["cost"]["baselines"]}
        self.assertIsNotNone(rows["b1"]["seconds_per_trace_hour"])
        self.assertGreaterEqual(rows["b1"]["seconds_per_trace_hour"], 0.0)
        self.assertIn("they are not reproducible", self.result.text)

    def test_an_agent_binary_is_not_started_when_robustness_is_not_asked_for(self) -> None:
        self.assertFalse(self.calls.exists())
        self.assertFalse(self.result.document["robustness"]["requested"])


class ImplicitInputsTests(unittest.TestCase):
    def setUp(self) -> None:
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)
        self.campaign = write_campaign(self.root, per_class=1)

    def test_a_support_file_inside_the_runs_directory_is_found(self) -> None:
        (self.campaign / "support.json").write_text(json.dumps(SUPPORT), encoding="utf-8")
        result = generate(self.campaign, self.root / "out")
        self.assertEqual(result.code, 0, result.stderr)
        self.assertTrue(result.document["support"]["given"])

    def test_an_overhead_file_of_another_agent_is_flagged(self) -> None:
        other = self.root / "overhead.json"
        other.write_text(
            json.dumps(overhead_document(version="0.0.1", sha="e" * 64)), encoding="utf-8"
        )
        result = generate(self.campaign, self.root / "out", "--overhead", str(other))
        note = result.document["cost"]["overhead"]["note"]
        self.assertIn("0.0.1", note)
        self.assertIn("is not the agent of the runs", note)
        self.assertIn("is not the agent of the runs", result.text)

    def test_runs_without_alerts_have_no_b0_and_the_report_says_which(self) -> None:
        (self.campaign / "memory-growth-1" / "alerts.jsonl").unlink()
        result = generate(self.campaign, self.root / "out")
        self.assertEqual(result.code, 0, result.stderr)
        notes = " ".join(result.document["notes"])
        self.assertIn("B0 is scored only on the runs that have an alerts.jsonl", notes)
        self.assertIn("memory-growth-1", notes)

    def test_without_any_alerts_file_b0_is_not_run_and_says_why(self) -> None:
        for path in self.campaign.glob("*/alerts.jsonl"):
            path.unlink()
        result = generate(self.campaign, self.root / "out")
        self.assertEqual(result.code, 0, result.stderr)
        ids = [row["id"] for row in result.document["detectors"]]
        self.assertNotIn("b0", ids)
        lines = {item["id"]: item for item in result.document["not_run"]}
        self.assertIn("no run has an alerts.jsonl", lines["b0"]["text"])


class RobustnessWithoutBinaryTests(unittest.TestCase):
    result: Generated
    directory: tempfile.TemporaryDirectory[str]

    @classmethod
    def setUpClass(cls) -> None:
        cls.directory = tempfile.TemporaryDirectory()
        root = Path(cls.directory.name)
        cls.result = generate(write_campaign(root, per_class=1), root / "out", "--robustness")

    @classmethod
    def tearDownClass(cls) -> None:
        cls.directory.cleanup()

    def test_b0_is_not_run_and_the_report_says_so(self) -> None:
        self.assertEqual(self.result.code, 0, self.result.stderr)
        section = self.result.document["robustness"]
        self.assertTrue(section["requested"])
        self.assertFalse(section["b0"]["run"])
        self.assertEqual(
            section["b0"]["reason"], "B0 not run: no agent binary given, pass one with --sysora"
        )
        self.assertIn("B0 not run: no agent binary given", self.result.text)
        for condition in section["conditions"][1:]:
            self.assertNotIn("b0", [row["id"] for row in condition["rows"]])

    def test_the_conditions_are_the_declared_perturbations(self) -> None:
        names = [item["name"] for item in self.result.document["robustness"]["conditions"]]
        expected = ["no perturbation"] + [item.name for item in default_perturbations(1)]
        self.assertEqual(names, expected)
        for item in default_perturbations(1):
            self.assertIn(item.name, self.result.text)

    def test_the_oracle_is_left_out_because_perturbing_a_trace_cannot_change_it(self) -> None:
        section = self.result.document["robustness"]
        for condition in section["conditions"]:
            self.assertNotIn("b7", [row["id"] for row in condition["rows"]])
        self.assertIn("the oracle is unchanged", section["oracle"])

    def test_the_unperturbed_row_has_no_change_and_perturbed_rows_have_one(self) -> None:
        conditions = self.result.document["robustness"]["conditions"]
        self.assertTrue(all(row["recall_change"] is None for row in conditions[0]["rows"]))
        changed = [row for row in conditions[1]["rows"] if row["id"] == "b1"]
        self.assertEqual(len(changed), 1)
        self.assertIsNotNone(changed[0]["recall_change"])

    def test_a_collector_that_is_missing_from_the_traces_changes_nothing(self) -> None:
        conditions = self.result.document["robustness"]["conditions"]
        first = next(item for item in conditions if item["kind"] == "collector")
        for row in first["rows"]:
            self.assertEqual(row["recall_change"], 0.0)

    def test_dropping_every_other_tick_still_keeps_the_oracle_out_and_b1_in(self) -> None:
        conditions = self.result.document["robustness"]["conditions"]
        budget = [item for item in conditions if item["kind"] == "budget"]
        self.assertEqual(len(budget), 2)
        for item in budget:
            self.assertIn("b1", [row["id"] for row in item["rows"]])


class RobustnessWithBinaryTests(unittest.TestCase):
    directory: tempfile.TemporaryDirectory[str]
    root: Path
    campaign: Path
    calls: Path
    result: Generated

    @classmethod
    def setUpClass(cls) -> None:
        cls.directory = tempfile.TemporaryDirectory()
        cls.root = Path(cls.directory.name)
        cls.campaign = write_campaign(cls.root, per_class=1)
        cls.calls = cls.root / "calls.jsonl"
        agent = write_agent(
            cls.root / "agent", lines=[finding(START + 154_000, "memory")], log=cls.calls
        )
        cls.result = generate(
            cls.campaign, cls.root / "out", "--robustness", "--sysora", str(agent)
        )

    @classmethod
    def tearDownClass(cls) -> None:
        cls.directory.cleanup()

    def test_b0_is_replayed_and_scored_under_every_perturbation(self) -> None:
        self.assertEqual(self.result.code, 0, self.result.stderr)
        section = self.result.document["robustness"]
        self.assertTrue(section["b0"]["run"])
        self.assertIsNone(section["b0"]["reason"])
        for condition in section["conditions"]:
            self.assertIn("b0", [row["id"] for row in condition["rows"]])
        self.assertNotIn("B0 not run", self.result.text)

    def test_the_agent_is_called_once_per_run_and_perturbation_with_the_config_of_the_run(
        self,
    ) -> None:
        calls = [json.loads(line) for line in self.calls.read_text(encoding="utf-8").splitlines()]
        runs = len(self.result.document["scope"]["runs"])
        self.assertEqual(len(calls), runs * len(default_perturbations(1)))
        configs = {call[1] for call in calls}
        expected = {str(path) for path in self.campaign.glob("*/sysora.toml")}
        self.assertEqual(configs, expected)
        for call in calls:
            self.assertEqual(call[0], "--config")
            self.assertEqual(call[2:5], ["replay", "--format", "json"])
            self.assertNotEqual(call[5], str(self.campaign))


class FailingBinaryTests(unittest.TestCase):
    def test_a_failing_agent_binary_stops_the_report_with_exit_code_two(self) -> None:
        with tempfile.TemporaryDirectory() as name:
            root = Path(name)
            campaign = write_campaign(root, per_class=1)
            agent = write_agent(root / "agent", status=4, stderr="cannot replay")
            result = generate(campaign, root / "out", "--robustness", "--sysora", str(agent))
            self.assertEqual(result.code, 2)
            self.assertIn("cannot replay", result.stderr)
            self.assertFalse((root / "out" / "report.md").exists())

    def test_a_missing_agent_binary_stops_the_report_with_exit_code_two(self) -> None:
        with tempfile.TemporaryDirectory() as name:
            root = Path(name)
            campaign = write_campaign(root, per_class=1)
            result = generate(
                campaign, root / "out", "--robustness", "--sysora", str(root / "absent")
            )
            self.assertEqual(result.code, 2)
            self.assertIn("could not be started", result.stderr)


if __name__ == "__main__":
    unittest.main()
