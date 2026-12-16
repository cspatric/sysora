import contextlib
import io
import json
import tempfile
import unittest
from pathlib import Path

from sysora_ml.cli import main
from sysora_ml.evaluation import (
    EvaluationError,
    Report,
    RunFiles,
    build_report,
    compare_reports,
    comparison_json,
    evaluate_run,
    render_comparison,
    render_text,
    to_json,
)

START = 1_700_000_000_000
INTERVAL_MS = 10_000
TICKS = 400
TIMELINE = f"""
schema = 1
[tolerance]
before_seconds = 30
after_seconds = 120

[[fault]]
id = "fill"
onset = {START + 200 * INTERVAL_MS}
end = {START + 260 * INTERVAL_MS}
domains = ["memory"]
"""

HEADER = (
    '{"trace":"header","schema":1,"version":"0.1.0","boot_id":"b",'
    f'"started_at":{START},"interval_ms":{INTERVAL_MS},"resource":{{}}}}\n'
)
SERIES = (
    '{"trace":"series","id":0,"metric":"mem.used_percent","unit":"percent",'
    '"kind":"gauge","labels":{}}\n'
)


def trace_text(jump_from: int = 200) -> str:
    lines = [HEADER, SERIES]
    for index in range(TICKS):
        value = 40.0 + (index % 3) * 0.1 if index < jump_from or index >= jump_from + 60 else 80.0
        lines.append(
            f'{{"trace":"tick","at":{START + index * INTERVAL_MS},"values":[[0,{value}]]}}\n'
        )
    return "".join(lines)


def finding(at: int, domain: str = "memory") -> str:
    return json.dumps(
        {
            "record": "finding",
            "schema": 2,
            "boot_id": "b",
            "seq": 1,
            "resource": {},
            "at": at,
            "observer": "threshold",
            "rule": "memory.high",
            "domain": domain,
            "severity": "warning",
            "phase": "raised",
            "metric": "mem.used_percent",
            "labels": {},
            "summary": "s",
            "evidence": {},
        }
    )


def run_cli(arguments: list[str]) -> tuple[int, str, str]:
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = main(arguments)
    return code, out.getvalue(), err.getvalue()


class RunFilesCase(unittest.TestCase):
    def setUp(self) -> None:
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        root = Path(self.directory.name)
        self.trace = root / "trace.jsonl"
        self.timeline = root / "timeline.toml"
        self.alerts = root / "alerts.jsonl"
        self.trace.write_text(trace_text(), encoding="utf-8")
        self.timeline.write_text(TIMELINE, encoding="utf-8")
        self.alerts.write_text(finding(START + 205 * INTERVAL_MS) + "\n", encoding="utf-8")


class EvaluationTests(RunFilesCase):
    def test_alerts_from_a_file_are_scored(self) -> None:
        score, torn = evaluate_run(RunFiles(self.trace, self.timeline, self.alerts), None)
        self.assertFalse(torn)
        self.assertEqual((score.faults, score.detected, score.relevant), (1, 1, 1))
        self.assertEqual(score.delays_ms, (5 * INTERVAL_MS,))

    def test_a_finding_with_evidence_windows_is_scored_like_one_without(self) -> None:
        at = START + 205 * INTERVAL_MS
        record = json.loads(finding(at))
        record["windows"] = [
            {
                "metric": "mem.used_percent",
                "labels": {},
                "from": at - 2 * INTERVAL_MS,
                "to": at,
                "points": 3,
                "bounded_by": {"at": at - 2 * INTERVAL_MS, "reason": "counter_reset"},
            }
        ]
        self.alerts.write_text(json.dumps(record) + "\n", encoding="utf-8")
        score, _ = evaluate_run(RunFiles(self.trace, self.timeline, self.alerts), None)
        self.assertEqual((score.faults, score.detected, score.relevant), (1, 1, 1))
        self.assertEqual(score.delays_ms, (5 * INTERVAL_MS,))

    def test_the_baseline_makes_its_own_alerts(self) -> None:
        score, _ = evaluate_run(RunFiles(self.trace, self.timeline), "b1")
        self.assertEqual((score.faults, score.detected), (1, 1))
        self.assertEqual(score.spurious, 0)

    def test_a_baseline_and_an_alert_file_are_exclusive(self) -> None:
        with self.assertRaises(EvaluationError):
            evaluate_run(RunFiles(self.trace, self.timeline, self.alerts), "b1")
        with self.assertRaises(EvaluationError):
            evaluate_run(RunFiles(self.trace, self.timeline), None)
        with self.assertRaises(EvaluationError):
            evaluate_run(RunFiles(self.trace, self.timeline), "b9")

    def test_known_conditions_are_ignored_and_reported(self) -> None:
        extra = (
            '\n[[condition]]\nid = "known"\ndomains = ["memory"]\nmetrics = ["mem.used_percent"]\n'
        )
        self.timeline.write_text(TIMELINE + extra, encoding="utf-8")
        score, _ = evaluate_run(RunFiles(self.trace, self.timeline, self.alerts), None)
        self.assertEqual((score.alerts, score.known, score.detected), (0, 1, 0))
        text = render_text(build_report("alerts", [score]))
        self.assertIn("1 more ignored as known conditions", text)

    def test_a_torn_trace_is_reported(self) -> None:
        self.trace.write_text(trace_text() + '{"trace":"tick","at', encoding="utf-8")
        _, torn = evaluate_run(RunFiles(self.trace, self.timeline, self.alerts), None)
        self.assertTrue(torn)

    def test_a_single_run_has_a_value_and_says_why_it_has_no_interval(self) -> None:
        score, _ = evaluate_run(RunFiles(self.trace, self.timeline, self.alerts), None)
        report = build_report("alerts", [score])
        self.assertEqual(report.recall.value, 1.0)
        self.assertIsNone(report.recall.interval)
        text = render_text(report)
        self.assertIn("no interval: an interval needs at least 5 runs and there are 1", text)
        self.assertIn("1 detected of 1", text)

    def test_five_runs_have_intervals_in_both_formats(self) -> None:
        score, _ = evaluate_run(RunFiles(self.trace, self.timeline, self.alerts), None)
        report = build_report("alerts", [score] * 5)
        self.assertIsNotNone(report.recall.interval)
        document = json.loads(to_json(report))
        self.assertEqual(document["recall"]["interval"]["level"], 0.95)
        self.assertEqual(document["totals"]["runs"], 5)
        self.assertIn("at 95%", render_text(report))

    def test_a_report_without_faults_says_so_and_never_shows_a_zero(self) -> None:
        trace = Path(self.directory.name) / "quiet.jsonl"
        trace.write_text(trace_text(jump_from=10_000), encoding="utf-8")
        empty = Path(self.directory.name) / "empty.toml"
        empty.write_text("schema = 1\n", encoding="utf-8")
        score, _ = evaluate_run(RunFiles(trace, empty), "b1")
        report = build_report("robust z-score", [score])
        self.assertIsNone(report.recall.value)
        self.assertIn(
            "recall                unavailable (the timelines have no faults)", render_text(report)
        )
        self.assertIsNone(json.loads(to_json(report))["recall"]["value"])

    def test_score_run_rejects_alerts_from_another_trace(self) -> None:
        with self.assertRaises(EvaluationError):
            self.alerts.write_text(finding(START + 99_999 * INTERVAL_MS) + "\n", encoding="utf-8")
            evaluate_run(RunFiles(self.trace, self.timeline, self.alerts), None)


class CommandTests(RunFilesCase):
    def test_the_command_prints_the_table(self) -> None:
        code, out, _ = run_cli(
            ["evaluate", "--run", str(self.trace), str(self.timeline), str(self.alerts)]
        )
        self.assertEqual(code, 0)
        self.assertIn("recall                1.000", out)
        self.assertIn("faults                1 detected of 1", out)

    def test_the_command_prints_json_for_a_baseline(self) -> None:
        code, out, _ = run_cli(
            [
                "evaluate",
                "--baseline",
                "b1",
                "--format",
                "json",
                "--run",
                str(self.trace),
                str(self.timeline),
            ]
        )
        self.assertEqual(code, 0)
        document = json.loads(out)
        self.assertEqual(document["detector"], "robust z-score")
        self.assertEqual(document["totals"]["detected"], 1)

    def test_the_wrong_number_of_files_is_a_usage_error(self) -> None:
        code, _, err = run_cli(["evaluate", "--run", str(self.trace), str(self.timeline)])
        self.assertEqual(code, 2)
        self.assertIn("TRACE TIMELINE ALERTS", err)
        code, _, err = run_cli(
            [
                "evaluate",
                "--baseline",
                "b1",
                "--run",
                str(self.trace),
                str(self.timeline),
                str(self.alerts),
            ]
        )
        self.assertEqual(code, 2)

    def test_a_missing_file_is_reported_without_a_traceback(self) -> None:
        code, _, err = run_cli(
            ["evaluate", "--baseline", "b1", "--run", "/nonexistent/t.jsonl", str(self.timeline)]
        )
        self.assertEqual(code, 2)
        self.assertTrue(err.startswith("error:"))


class ComparisonTests(RunFilesCase):
    def reports(self, count: int) -> tuple[Report, Report]:
        given, _ = evaluate_run(RunFiles(self.trace, self.timeline, self.alerts), None)
        baseline, _ = evaluate_run(RunFiles(self.trace, self.timeline), "b1")
        return build_report("alerts", [given] * count), build_report("b1", [baseline] * count)

    def test_identical_runs_have_a_zero_difference_with_an_interval(self) -> None:
        first, second = self.reports(6)
        comparison = compare_reports(first, second)
        recall = {name: value for name, value, _, _ in comparison.differences}["recall"]
        self.assertEqual(recall.value, 0.0)
        assert recall.interval is not None
        self.assertEqual((recall.interval.low, recall.interval.high), (0.0, 0.0))

    def test_a_difference_with_too_few_runs_says_why(self) -> None:
        first, second = self.reports(2)
        comparison = compare_reports(first, second)
        recall = {name: value for name, value, _, _ in comparison.differences}["recall"]
        self.assertIsNone(recall.interval)
        self.assertIn("at least 5 runs", recall.reason or "")

    def test_a_statistic_missing_on_either_side_has_no_difference(self) -> None:
        empty = Path(self.directory.name) / "empty.toml"
        empty.write_text("schema = 1\n", encoding="utf-8")
        given, _ = evaluate_run(RunFiles(self.trace, empty, self.alerts), None)
        baseline, _ = evaluate_run(RunFiles(self.trace, empty), "b1")
        comparison = compare_reports(
            build_report("alerts", [given] * 6), build_report("b1", [baseline] * 6)
        )
        recall = {name: value for name, value, _, _ in comparison.differences}["recall"]
        self.assertIsNone(recall.value)
        self.assertEqual(recall.reason, "the timelines have no faults")

    def test_the_runs_must_be_the_same_on_both_sides(self) -> None:
        first, _ = self.reports(3)
        _, second = self.reports(4)
        with self.assertRaises(EvaluationError):
            compare_reports(first, second)

    def test_the_command_prints_both_detectors_and_their_difference(self) -> None:
        arguments = ["compare", "--run", str(self.trace), str(self.timeline), str(self.alerts)]
        code, out, _ = run_cli(arguments)
        self.assertEqual(code, 0)
        self.assertIn("detector              alerts", out)
        self.assertIn("detector              robust z-score", out)
        self.assertIn("difference, alerts minus robust z-score, paired by run", out)
        code, out, _ = run_cli([*arguments, "--format", "json"])
        document = json.loads(out)
        self.assertEqual(sorted(document), ["differences", "first", "second"])
        self.assertIn("recall", document["differences"])

    def test_the_command_compares_two_alert_files(self) -> None:
        files = [str(self.trace), str(self.timeline), str(self.alerts), str(self.alerts)]
        code, out, _ = run_cli(["compare", "--run", *files])
        self.assertEqual(code, 0)
        self.assertIn("detector              second alerts", out)
        self.assertIn("difference, alerts minus second alerts, paired by run", out)
        self.assertNotIn("robust z-score", out)
        code, out, _ = run_cli(["compare", "--run", *files, "--format", "json"])
        self.assertEqual(json.loads(out)["differences"]["recall"]["value"], 0.0)

    def test_second_alerts_are_given_for_every_run_or_none(self) -> None:
        three = [str(self.trace), str(self.timeline), str(self.alerts)]
        cases = [
            ["--run", *three, "--run", *three, str(self.alerts)],
            ["--run", *three, str(self.alerts), "--baseline", "b1"],
            ["--run", *three[:2]],
            ["--run", *three, str(self.alerts), str(self.alerts)],
        ]
        for arguments in cases:
            with self.subTest(arguments=arguments):
                code, out, err = run_cli(["compare", *arguments])
                self.assertEqual(code, 2)
                self.assertEqual(out, "")
                self.assertTrue(err.startswith("error:"))

    def test_the_command_reports_bad_input(self) -> None:
        code, _, err = run_cli(
            ["compare", "--run", "/nonexistent", str(self.timeline), str(self.alerts)]
        )
        self.assertEqual(code, 2)
        self.assertTrue(err.startswith("error:"))

    def test_the_renderers_agree_with_the_values(self) -> None:
        first, second = self.reports(6)
        comparison = compare_reports(first, second)
        self.assertIn("recall", render_comparison(comparison))
        self.assertEqual(
            json.loads(comparison_json(comparison))["differences"]["recall"]["value"], 0.0
        )
