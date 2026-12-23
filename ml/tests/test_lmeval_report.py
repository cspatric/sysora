import contextlib
import io
import json
import unittest
from pathlib import Path
from typing import Any

from sysora_ml.cli import main
from sysora_ml.lmeval import (
    Attempt,
    Diagnosis,
    DiagnosisError,
    DiagnosisScore,
    InputError,
    Result,
    Task,
    ToolCalls,
    Truth,
    compare,
    render_json,
    render_text,
    score_diagnosis,
    summarize,
)
from test_lmeval_builders import BREAKS, GOOD, NEEDS_GIT, WRONG, Workspace, write_patch_task

DIAGNOSIS_TASK = Task(
    "d", "diagnosis", "why", None, None, None, Truth("diagnosis", "memory_leak", ("a", "b"))
)
ABSTAIN_TASK = Task("n", "diagnosis", "calm", None, None, None, Truth("abstain", "", ()))


def attempt(
    mechanism: str = "memory_leak", culprits: tuple[str, ...] = ("a",), abstain: bool = False
) -> Attempt:
    return Attempt("d", 0, "diagnosis", None, Diagnosis(abstain, mechanism, culprits), None)


def patch_result(task: str, seed: int, outcome: str, calls: ToolCalls | None = None) -> Result:
    return Result(task, seed, "patch", outcome, "", None, calls)


class DiagnosisScoreTests(unittest.TestCase):
    def test_the_mechanism_must_match_exactly(self) -> None:
        self.assertTrue(score_diagnosis(DIAGNOSIS_TASK, attempt()).mechanism_correct)
        self.assertFalse(score_diagnosis(DIAGNOSIS_TASK, attempt("memory-leak")).mechanism_correct)
        self.assertFalse(score_diagnosis(DIAGNOSIS_TASK, attempt("Memory_leak")).mechanism_correct)

    def test_a_culprit_counts_when_it_is_within_the_first_k_names(self) -> None:
        ranked = attempt(culprits=("x", "y", "b", "z"))
        hits = dict(score_diagnosis(DIAGNOSIS_TASK, ranked, (1, 2, 3, 4)).culprit_hits)
        self.assertEqual(hits, {1: False, 2: False, 3: True, 4: True})

    def test_names_are_compared_without_surrounding_space(self) -> None:
        found = score_diagnosis(DIAGNOSIS_TASK, attempt(culprits=("  a ",)))
        self.assertEqual(dict(found.culprit_hits), {1: True, 3: True})

    def test_any_of_several_true_culprits_is_a_hit(self) -> None:
        self.assertEqual(
            dict(score_diagnosis(DIAGNOSIS_TASK, attempt(culprits=("b",))).culprit_hits)[1], True
        )

    def test_no_culprit_named_is_a_miss_not_an_error(self) -> None:
        found = score_diagnosis(DIAGNOSIS_TASK, attempt(culprits=()))
        self.assertEqual(dict(found.culprit_hits), {1: False, 3: False})

    def test_abstaining_where_a_fault_exists_is_wrong_on_every_count(self) -> None:
        found = score_diagnosis(DIAGNOSIS_TASK, attempt("", (), abstain=True))
        self.assertEqual(
            (found.abstained, found.abstention_correct, found.mechanism_correct),
            (True, False, False),
        )
        self.assertEqual(dict(found.culprit_hits), {1: False, 3: False})

    def test_abstaining_on_a_quiet_window_is_right(self) -> None:
        found = score_diagnosis(ABSTAIN_TASK, attempt("", (), abstain=True))
        self.assertTrue(found.abstention_correct)
        self.assertIsNone(found.mechanism_correct)
        self.assertEqual(found.culprit_hits, ())

    def test_diagnosing_a_quiet_window_is_a_false_alarm(self) -> None:
        found = score_diagnosis(ABSTAIN_TASK, attempt())
        self.assertFalse(found.abstention_correct)

    def test_ranks_below_one_and_mismatched_kinds_are_errors(self) -> None:
        with self.assertRaises(DiagnosisError):
            score_diagnosis(DIAGNOSIS_TASK, attempt(), (0,))
        with self.assertRaises(DiagnosisError):
            score_diagnosis(DIAGNOSIS_TASK, Attempt("d", 0, "patch", "x", None, None))


def diagnosis_result(task: str, score: DiagnosisScore) -> Result:
    return Result(task, 0, "diagnosis", None, "", score, None)


class SummaryTests(unittest.TestCase):
    def patch_results(self) -> list[Result]:
        outcomes = (
            ["resolved"] * 4
            + ["regression"] * 2
            + ["tests_failed"] * 2
            + ["patch_not_applied", "unverified"]
        )
        return [
            patch_result(f"t{number}", number % 2, outcome)
            for number, outcome in enumerate(outcomes)
        ]

    def test_outcomes_are_counted_and_every_name_is_present(self) -> None:
        arm = summarize("m", self.patch_results(), tasks=10, missing=0)
        assert arm.patch is not None
        self.assertEqual(
            dict(arm.patch.outcomes),
            {
                "resolved": 4,
                "patch_not_applied": 1,
                "tests_failed": 2,
                "regression": 2,
                "timeout": 0,
                "unverified": 1,
            },
        )

    def test_the_resolution_and_regression_rates_carry_wilson_intervals(self) -> None:
        arm = summarize("m", self.patch_results(), tasks=10, missing=0)
        assert arm.patch is not None
        resolution, regression = arm.patch.resolution, arm.patch.regression
        self.assertEqual((resolution.successes, resolution.total, resolution.value), (4, 10, 0.4))
        self.assertAlmostEqual(resolution.low or 0.0, 0.1682, places=3)
        self.assertAlmostEqual(resolution.high or 0.0, 0.6873, places=3)
        self.assertEqual((regression.successes, regression.value), (2, 0.2))

    def test_an_unverified_attempt_is_not_a_resolution(self) -> None:
        arm = summarize("m", [patch_result("t", 0, "unverified")] * 3, tasks=1, missing=0)
        assert arm.patch is not None
        self.assertEqual(arm.patch.resolution.value, 0.0)
        self.assertEqual(arm.patch.outcomes["unverified"], 3)

    def test_the_rate_of_every_seed_is_reported(self) -> None:
        arm = summarize("m", self.patch_results(), tasks=10, missing=0)
        assert arm.patch is not None
        by_seed = arm.patch.resolution_by_seed
        self.assertEqual(sorted(by_seed), [0, 1])
        self.assertEqual(by_seed[0].total + by_seed[1].total, 10)
        self.assertEqual(by_seed[0].successes + by_seed[1].successes, 4)
        self.assertEqual(arm.seeds, (0, 1))

    def test_seeds_are_averaged_per_task_before_the_bootstrap(self) -> None:
        results = [
            patch_result("a", 0, "resolved"),
            patch_result("a", 1, "tests_failed"),
            patch_result("b", 0, "resolved"),
            patch_result("b", 1, "resolved"),
        ]
        arm = summarize("m", results, tasks=2, missing=0)
        assert arm.patch is not None
        self.assertEqual(arm.patch.resolution_by_task.value, 0.75)
        self.assertEqual(arm.patch.resolution_by_task.items, 2)
        self.assertIsNone(arm.patch.resolution_by_task.interval)

    def test_tool_call_validity_is_pooled_over_the_attempts_that_report_it(self) -> None:
        results = [
            patch_result("a", 0, "resolved", ToolCalls(10, 9)),
            patch_result("b", 0, "resolved", ToolCalls(30, 24)),
            patch_result("c", 0, "resolved"),
        ]
        arm = summarize("m", results, tasks=3, missing=0)
        self.assertEqual((arm.tool_calls.successes, arm.tool_calls.total), (33, 40))
        self.assertEqual(arm.tool_calls.value, 0.825)
        self.assertEqual(arm.tool_attempts, 2)

    def test_tool_calls_that_nobody_reported_are_not_a_zero(self) -> None:
        arm = summarize("m", [patch_result("a", 0, "resolved")], tasks=1, missing=0)
        self.assertIsNone(arm.tool_calls.value)
        self.assertEqual(arm.tool_attempts, 0)
        self.assertIn("valid tool calls not measured", render_text([arm]))

    def test_diagnosis_metrics_follow_the_hand_counted_values(self) -> None:
        scores = [
            DiagnosisScore(False, False, True, ((1, True), (3, True))),
            DiagnosisScore(False, False, False, ((1, False), (3, True))),
            DiagnosisScore(False, True, False, ((1, False), (3, False))),
            DiagnosisScore(True, True, None, ()),
            DiagnosisScore(True, False, None, ()),
        ]
        arm = summarize("m", [diagnosis_result(f"d{n}", s) for n, s in enumerate(scores)], 5, 0)
        found = arm.diagnosis
        assert found is not None
        self.assertEqual((found.attempts, found.expecting_diagnosis), (5, 3))
        self.assertEqual((found.mechanism.successes, found.mechanism.total), (1, 3))
        self.assertEqual((found.culprit_hits[1].successes, found.culprit_hits[3].successes), (1, 2))
        self.assertEqual((found.abstention.successes, found.abstention.total), (3, 5))
        self.assertEqual((found.false_abstentions, found.false_diagnoses), (1, 1))
        self.assertIsNone(arm.patch)

    def test_no_attempt_of_a_kind_means_no_section_for_it(self) -> None:
        arm = summarize("m", [patch_result("a", 0, "resolved")], 1, 0)
        self.assertIsNone(arm.diagnosis)

    def test_only_quiet_windows_leave_the_mechanism_unmeasured(self) -> None:
        arm = summarize("m", [diagnosis_result("n", DiagnosisScore(True, True, None, ()))], 1, 0)
        assert arm.diagnosis is not None
        self.assertIsNone(arm.diagnosis.mechanism.value)


class ComparisonTests(unittest.TestCase):
    def results(self, outcomes: list[str]) -> list[Result]:
        return [patch_result(f"t{number}", 0, outcome) for number, outcome in enumerate(outcomes)]

    def test_the_paired_difference_is_taken_over_the_same_tasks(self) -> None:
        first = self.results(
            ["resolved", "resolved", "tests_failed", "resolved", "regression", "resolved"]
        )
        second = self.results(
            ["tests_failed", "resolved", "tests_failed", "tests_failed", "regression", "resolved"]
        )
        found = compare(("a", first), ("b", second), resamples=300, seed=2)
        self.assertEqual((found.first, found.second, found.tasks), ("a", "b", 6))
        assert found.resolution is not None
        self.assertAlmostEqual(found.resolution.value or 0.0, 2 / 6)
        assert found.resolution.interval is not None
        self.assertLessEqual(found.resolution.interval.low, 2 / 6)
        self.assertGreaterEqual(found.resolution.interval.high, 2 / 6)
        assert found.regression is not None
        self.assertEqual(found.regression.value, 0.0)
        self.assertIsNone(found.mechanism)

    def test_the_comparison_is_deterministic_in_its_seed(self) -> None:
        first = self.results(["resolved", "tests_failed"] * 5)
        second = self.results(["tests_failed", "resolved"] * 5)
        one = compare(("a", first), ("b", second), resamples=200, seed=9)
        two = compare(("a", first), ("b", second), resamples=200, seed=9)
        self.assertEqual(one, two)

    def test_arms_over_different_tasks_cannot_be_compared(self) -> None:
        first = self.results(["resolved"] * 6)
        second = self.results(["resolved"] * 5)
        with self.assertRaises(InputError) as raised:
            compare(("a", first), ("b", second))
        self.assertIn("t5 seed 0", str(raised.exception))

    def test_arms_over_different_seeds_cannot_be_compared(self) -> None:
        first = [patch_result("t", 0, "resolved")]
        second = [patch_result("t", 1, "resolved")]
        with self.assertRaises(InputError):
            compare(("a", first), ("b", second))

    def test_diagnosis_arms_are_compared_on_the_mechanism(self) -> None:
        def arm(correct: list[bool]) -> list[Result]:
            return [
                diagnosis_result(f"d{n}", DiagnosisScore(False, False, value, ((1, value),)))
                for n, value in enumerate(correct)
            ]

        found = compare(("a", arm([True] * 6)), ("b", arm([True, False, False, True, False, True])))
        assert found.mechanism is not None
        self.assertAlmostEqual(found.mechanism.value or 0.0, 0.5)
        self.assertIsNone(found.resolution)


class RenderTests(unittest.TestCase):
    def arm(self) -> Any:
        results = [
            patch_result(f"t{n}", 0, "resolved" if n < 4 else "tests_failed") for n in range(10)
        ]
        return summarize("model-a", results, 10, 0)

    def test_the_text_states_the_executor_is_not_a_sandbox(self) -> None:
        self.assertIn("NOT A SANDBOX", render_text([self.arm()]))

    def test_the_text_reports_counts_rates_and_intervals(self) -> None:
        text = render_text([self.arm()])
        self.assertIn("arm model-a: 10 tasks, seeds 0", text)
        self.assertIn("resolved 4, patch_not_applied 0, tests_failed 6", text)
        self.assertIn("resolution rate 0.400 (4/10), Wilson 95% [0.168, 0.687]", text)
        self.assertIn("unverified attempts count as not resolved", text)

    def test_the_text_of_a_comparison_names_both_arms(self) -> None:
        arm = self.arm()
        first = [patch_result(f"t{n}", 0, "resolved") for n in range(6)]
        second = [patch_result(f"t{n}", 0, "tests_failed") for n in range(6)]
        found = compare(("model-a", first), ("model-b", second), resamples=100)
        text = render_text([arm], found)
        self.assertIn("paired difference, model-a minus model-b, over the same 6 tasks", text)
        self.assertIn("resolution +1.000 over 6 tasks, bootstrap 95% [+1.000, +1.000]", text)
        self.assertIn("mechanism exact match not measured: no task of this kind", text)

    def test_the_json_is_valid_stable_and_carries_the_notice(self) -> None:
        arm = self.arm()
        document = json.loads(render_json([arm]))
        self.assertFalse(document["sandbox"])
        self.assertEqual(document["executor"], "LocalExecutor")
        self.assertIn("NOT A SANDBOX", document["notice"])
        patch = document["arms"][0]["patch"]
        self.assertEqual(patch["outcomes"]["resolved"], 4)
        self.assertEqual(patch["resolution"]["successes"], 4)
        self.assertEqual(patch["resolution"]["total"], 10)
        self.assertAlmostEqual(patch["resolution"]["wilson_low"], 0.1682, places=3)
        self.assertIsNone(document["arms"][0]["diagnosis"])
        self.assertIsNone(document["arms"][0]["tool_calls"]["value"])
        self.assertIsNone(document["comparison"])
        self.assertEqual(render_json([arm]), render_json([arm]))


def invoke(arguments: list[str]) -> tuple[int, str, str]:
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = main(["lm", "eval", *arguments])
    return code, out.getvalue(), err.getvalue()


def attempts_file(path: Path, patches: dict[str, str], seed: int = 0, **extra: Any) -> Path:
    lines = [
        json.dumps(
            {"schema": 1, "task_id": name, "seed": seed, "kind": "patch", "patch": patch, **extra}
        )
        for name, patch in patches.items()
    ]
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")
    return path


@NEEDS_GIT
class CommandTests(Workspace):
    NAMES = ("one", "two", "three", "four", "five", "six")

    def setUp(self) -> None:
        super().setUp()
        self.tasks = self.root / "tasks"
        self.tasks.mkdir()
        for name in self.NAMES:
            write_patch_task(self.tasks, name)

    def attempts(self, name: str, patches: list[str], **extra: Any) -> Path:
        chosen = dict(zip(self.NAMES, patches, strict=False))
        return attempts_file(self.root / f"{name}.jsonl", chosen, **extra)

    def candidate(self) -> Path:
        return self.attempts(
            "candidate",
            [GOOD, GOOD, BREAKS, WRONG, GOOD, GOOD],
            tool_calls={"total": 4, "valid": 3},
        )

    def baseline(self) -> Path:
        return self.attempts("baseline", [WRONG, GOOD, WRONG, WRONG, GOOD, BREAKS])

    def two(self) -> Path:
        return self.attempts("two", [GOOD, BREAKS])

    def test_one_arm_prints_the_counts_and_the_intervals(self) -> None:
        code, out, err = invoke(["--tasks", str(self.tasks), "--attempts", str(self.candidate())])
        self.assertEqual((code, err), (0, ""))
        self.assertIn("arm candidate: 6 tasks, seeds 0", out)
        self.assertIn("resolved 4, patch_not_applied 0, tests_failed 1, regression 1", out)
        self.assertIn("resolution rate 0.667 (4/6)", out)
        self.assertIn("valid tool calls 0.750 (18/24)", out)
        self.assertIn("NOT A SANDBOX", out)

    def test_two_arms_print_a_paired_difference(self) -> None:
        code, out, _ = invoke(
            [
                "--tasks",
                str(self.tasks),
                "--attempts",
                str(self.candidate()),
                "--baseline-attempts",
                str(self.baseline()),
                "--resamples",
                "200",
                "--seed",
                "3",
            ]
        )
        self.assertEqual(code, 0)
        self.assertIn("arm baseline: 6 tasks", out)
        self.assertIn("paired difference, candidate minus baseline, over the same 6 tasks", out)
        self.assertIn("resolution +0.333 over 6 tasks", out)

    def test_json_output_is_one_document(self) -> None:
        code, out, _ = invoke(
            [
                "--tasks",
                str(self.tasks),
                "--attempts",
                str(self.two()),
                "--allow-partial",
                "--format",
                "json",
            ]
        )
        self.assertEqual(code, 0)
        arm = json.loads(out)["arms"][0]
        self.assertEqual(arm["patch"]["resolution"]["successes"], 1)
        self.assertEqual(arm["patch"]["outcomes"]["regression"], 1)
        self.assertEqual(arm["missing_attempts"], 4)

    def test_the_seed_changes_the_interval_and_nothing_else(self) -> None:
        arguments = [
            "--tasks",
            str(self.tasks),
            "--attempts",
            str(self.two()),
            "--allow-partial",
            "--format",
            "json",
        ]
        first = json.loads(invoke([*arguments, "--seed", "1"])[1])
        again = json.loads(invoke([*arguments, "--seed", "1"])[1])
        self.assertEqual(first, again)
        other = json.loads(invoke([*arguments, "--seed", "2"])[1])
        self.assertEqual(
            first["arms"][0]["patch"]["resolution"], other["arms"][0]["patch"]["resolution"]
        )

    def test_missing_attempts_are_an_error_unless_partial_is_allowed(self) -> None:
        code, _, err = invoke(["--tasks", str(self.tasks), "--attempts", str(self.two())])
        self.assertEqual(code, 2)
        self.assertIn("4 attempts are missing", err)
        code, out, _ = invoke(
            ["--tasks", str(self.tasks), "--attempts", str(self.two()), "--allow-partial"]
        )
        self.assertEqual(code, 0)
        self.assertIn("4 attempts are missing and count as nothing", out)

    def test_bad_inputs_are_usage_errors(self) -> None:
        broken = self.root / "broken.jsonl"
        broken.write_text("{oops\n", encoding="utf-8")
        for arguments in (
            ["--tasks", str(self.tasks), "--attempts", str(broken)],
            ["--tasks", str(self.root / "missing"), "--attempts", str(broken)],
            ["--tasks", str(self.tasks), "--attempts", str(self.root / "missing.jsonl")],
            ["--tasks", str(self.tasks), "--attempts", str(broken), "--resamples", "0"],
        ):
            with self.subTest(arguments):
                code, out, err = invoke(arguments)
                self.assertEqual((code, out), (2, ""))
                self.assertTrue(err.startswith("error: "))

    def test_check_tasks_accepts_sound_tasks_and_refuses_broken_ones(self) -> None:
        single = self.root / "single"
        single.mkdir()
        write_patch_task(single, "one")
        attempts = attempts_file(self.root / "one.jsonl", {"one": GOOD})
        arguments = ["--tasks", str(single), "--attempts", str(attempts), "--check-tasks"]
        self.assertEqual(invoke(arguments)[0], 0)
        fixed = "def add(a, b):\n    return a + b\n\n\ndef double(a):\n    return a * 2\n"
        (single / "one" / "workspace" / "calc.py").write_text(fixed, encoding="utf-8")
        code, out, _ = invoke(arguments)
        self.assertEqual(code, 1)
        self.assertEqual(
            out.strip().splitlines(),
            [
                "one: the fail-to-pass test 'tests.test_calc.CalcTests.test_add' "
                "passes before any patch"
            ],
        )

    def test_diagnosis_tasks_are_scored_without_running_anything(self) -> None:
        diagnosis = self.root / "diagnosis"
        for name, table in {
            "d1": {"expect": "diagnosis", "mechanism": "memory_leak", "culprits": ["proc:a"]},
            "d2": {"expect": "abstain"},
        }.items():
            directory = diagnosis / name
            directory.mkdir(parents=True)
            (directory / "task.json").write_text(
                json.dumps(
                    {
                        "schema": 1,
                        "id": name,
                        "kind": "diagnosis",
                        "description": "d",
                        "diagnosis": table,
                    }
                ),
                encoding="utf-8",
            )
        lines = [
            {
                "task_id": "d1",
                "diagnosis": {
                    "abstain": False,
                    "mechanism": "memory_leak",
                    "culprits": ["x", "proc:a"],
                },
            },
            {"task_id": "d2", "diagnosis": {"abstain": True}},
        ]
        path = self.root / "diag.jsonl"
        path.write_text(
            "".join(
                json.dumps({"schema": 1, "seed": 0, "kind": "diagnosis", **line}) + "\n"
                for line in lines
            ),
            encoding="utf-8",
        )
        code, out, _ = invoke(
            ["--tasks", str(diagnosis), "--attempts", str(path), "--rank", "1", "--rank", "2"]
        )
        self.assertEqual(code, 0)
        self.assertIn("diagnosis attempts 2, 1 with a fault", out)
        self.assertIn("mechanism exact match 1.000 (1/1)", out)
        self.assertIn("culprit hit at 1 0.000 (0/1)", out)
        self.assertIn("culprit hit at 2 1.000 (1/1)", out)
        self.assertIn("abstention correct 1.000 (2/2)", out)


if __name__ == "__main__":
    unittest.main()
