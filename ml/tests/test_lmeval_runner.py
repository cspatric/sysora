import unittest
from pathlib import Path

from sysora_ml.lmeval import (
    Attempt,
    InputError,
    LocalExecutor,
    check_task,
    evaluate_patch,
    load_task,
    run_attempts,
)
from sysora_ml.lmeval.runner import (
    FAILED,
    GROUP_FIX,
    GROUP_KEEP,
    PASSED,
    TIMED_OUT,
    UNRUNNABLE,
    ExecutedTest,
    decide,
)
from test_lmeval_builders import (
    BREAKS,
    DOES_NOT_APPLY,
    ESCAPES,
    FIX,
    GOOD,
    KEEP,
    LOOPS,
    NEEDS_GIT,
    TEST_CALC,
    TOUCHES_TESTS,
    WRONG,
    RecordingExecutor,
    Workspace,
    write_patch_task,
)


def executed(status: str, group: str = GROUP_FIX, name: str = "t") -> ExecutedTest:
    return ExecutedTest(name, group, status, 0.0)


class DecideTests(unittest.TestCase):
    def test_every_test_passing_is_a_resolution(self) -> None:
        outcome, _ = decide([executed(PASSED), executed(PASSED, GROUP_KEEP)])
        self.assertEqual(outcome, "resolved")

    def test_a_fail_to_pass_test_that_fails_is_tests_failed(self) -> None:
        outcome, reason = decide([executed(FAILED, name="a"), executed(PASSED, GROUP_KEEP)])
        self.assertEqual(outcome, "tests_failed")
        self.assertIn("'a'", reason)

    def test_a_pass_to_pass_test_that_fails_is_a_regression_even_if_the_fix_works(self) -> None:
        outcome, reason = decide([executed(PASSED), executed(FAILED, GROUP_KEEP, "b")])
        self.assertEqual(outcome, "regression")
        self.assertIn("'b'", reason)

    def test_a_regression_outranks_a_failed_fix(self) -> None:
        outcome, _ = decide([executed(FAILED), executed(FAILED, GROUP_KEEP)])
        self.assertEqual(outcome, "regression")

    def test_a_timeout_outranks_everything_but_a_test_that_could_not_start(self) -> None:
        self.assertEqual(decide([executed(FAILED, GROUP_KEEP), executed(TIMED_OUT)])[0], "timeout")
        self.assertEqual(decide([executed(TIMED_OUT), executed(UNRUNNABLE)])[0], "unverified")

    def test_a_test_that_could_not_start_is_never_a_verdict(self) -> None:
        outcome, reason = decide([executed(PASSED), executed(UNRUNNABLE, name="c")])
        self.assertEqual(outcome, "unverified")
        self.assertIn("'c'", reason)

    def test_no_test_at_all_is_still_a_decision_the_caller_must_not_trust(self) -> None:
        self.assertEqual(decide([])[0], "resolved")


@NEEDS_GIT
class PatchOutcomeTests(Workspace):
    def test_a_correct_patch_is_resolved(self) -> None:
        task = self.task()
        found = evaluate_patch(task, GOOD, LocalExecutor())
        self.assertEqual(found.outcome, "resolved")
        self.assertEqual(
            [(run.test, run.group, run.status) for run in found.runs],
            [(FIX, GROUP_FIX, PASSED), (KEEP, GROUP_KEEP, PASSED)],
        )

    def test_a_patch_that_does_not_apply_is_reported_as_such_and_no_test_runs(self) -> None:
        found = evaluate_patch(self.task(), DOES_NOT_APPLY, LocalExecutor())
        self.assertEqual(found.outcome, "patch_not_applied")
        self.assertEqual(found.runs, ())
        self.assertTrue(found.reason)

    def test_a_patch_that_breaks_a_pass_to_pass_test_is_a_regression(self) -> None:
        found = evaluate_patch(self.task(), BREAKS, LocalExecutor())
        self.assertEqual(found.outcome, "regression")
        self.assertEqual(
            [(run.test, run.status) for run in found.runs], [(FIX, PASSED), (KEEP, FAILED)]
        )

    def test_a_patch_that_does_not_fix_the_bug_fails_the_tests(self) -> None:
        found = evaluate_patch(self.task(), WRONG, LocalExecutor())
        self.assertEqual(found.outcome, "tests_failed")
        self.assertEqual([run.status for run in found.runs], [FAILED, PASSED])

    def test_a_patch_that_never_returns_is_a_timeout(self) -> None:
        found = evaluate_patch(self.task(timeout=1.0), LOOPS, LocalExecutor())
        self.assertEqual(found.outcome, "timeout")
        self.assertEqual([run.status for run in found.runs], [TIMED_OUT])
        self.assertLess(found.runs[0].seconds, 10)

    def test_a_patch_that_writes_outside_the_workspace_is_refused_before_anything_runs(
        self,
    ) -> None:
        executor = RecordingExecutor()
        found = evaluate_patch(self.task(), ESCAPES, executor)
        self.assertEqual(found.outcome, "patch_not_applied")
        self.assertIn("refused before anything ran", found.reason)
        self.assertIn("leaves the workspace", found.reason)
        self.assertEqual(executor.calls, [])
        self.assertEqual(list(self.root.parent.glob("outside.txt")), [])

    def test_a_patch_that_edits_the_hidden_tests_is_refused_before_anything_runs(self) -> None:
        executor = RecordingExecutor()
        found = evaluate_patch(self.task(), TOUCHES_TESTS, executor)
        self.assertEqual(found.outcome, "patch_not_applied")
        self.assertIn("protected path 'tests/test_calc.py'", found.reason)
        self.assertEqual(executor.calls, [])

    def test_an_empty_patch_never_resolves_anything(self) -> None:
        executor = RecordingExecutor()
        found = evaluate_patch(self.task(), "", executor)
        self.assertEqual(found.outcome, "patch_not_applied")
        self.assertEqual(executor.calls, [])

    def test_the_hidden_tests_replace_a_weakened_copy_in_the_workspace(self) -> None:
        directory = write_patch_task(self.root, "weak")
        weak = TEST_CALC.replace("add(2, 3), 5", "add(2, 3), 6")
        (directory / "workspace" / "tests" / "test_calc.py").write_text(weak, encoding="utf-8")
        found = evaluate_patch(load_task(directory), WRONG, LocalExecutor())
        self.assertEqual(found.outcome, "tests_failed")

    def test_the_base_workspace_is_never_changed(self) -> None:
        task = self.task()
        assert task.workspace is not None
        before = {
            path.name: path.read_bytes() for path in task.workspace.rglob("*") if path.is_file()
        }
        evaluate_patch(task, GOOD, LocalExecutor())
        evaluate_patch(task, BREAKS, LocalExecutor())
        after = {
            path.name: path.read_bytes() for path in task.workspace.rglob("*") if path.is_file()
        }
        self.assertEqual(before, after)

    def test_tests_that_cannot_start_leave_the_attempt_unverified(self) -> None:
        missing = str(self.root / "no-such-python")
        found = evaluate_patch(self.task(command=[missing, "{test}"]), GOOD, LocalExecutor())
        self.assertEqual(found.outcome, "unverified")
        self.assertEqual([run.status for run in found.runs], [UNRUNNABLE])

    def test_a_missing_git_leaves_the_attempt_unverified_not_failed(self) -> None:
        found = evaluate_patch(self.task(), GOOD, LocalExecutor(path=str(self.root / "empty")))
        self.assertEqual(found.outcome, "unverified")
        self.assertIn("git could not be started", found.reason)

    def test_the_patch_is_checked_before_it_is_applied_and_everything_is_an_argv_list(self) -> None:
        executor = RecordingExecutor()
        evaluate_patch(self.task(), GOOD, executor)
        self.assertEqual(executor.calls[0][:4], ["git", "apply", "--whitespace=nowarn", "--check"])
        self.assertEqual(executor.calls[1][:3], ["git", "apply", "--whitespace=nowarn"])
        self.assertNotIn("--check", executor.calls[1])
        self.assertEqual(executor.calls[0][-1], executor.calls[1][-1])
        self.assertTrue(executor.calls[0][-1].endswith("patch.diff"))
        self.assertEqual([call[-1] for call in executor.calls[2:]], [FIX, KEEP])
        self.assertTrue(all(isinstance(part, str) for call in executor.calls for part in call))

    def test_the_scratch_directory_is_removed(self) -> None:
        executor = RecordingExecutor()
        evaluate_patch(self.task(), GOOD, executor)
        scratch = Path(executor.calls[0][-1]).parent
        self.assertFalse(scratch.exists())


@NEEDS_GIT
class TaskCheckTests(Workspace):
    def test_a_sound_task_has_no_problem(self) -> None:
        self.assertEqual(check_task(self.task(), LocalExecutor()), [])

    def test_a_fail_to_pass_test_that_already_passes_is_a_problem(self) -> None:
        task = self.task(fail_to_pass=[KEEP], pass_to_pass=[])
        self.assertEqual(
            check_task(task, LocalExecutor()),
            [f"fix-add: the fail-to-pass test {KEEP!r} passes before any patch"],
        )

    def test_a_pass_to_pass_test_that_already_fails_is_a_problem(self) -> None:
        task = self.task(fail_to_pass=[FIX], pass_to_pass=[FIX.replace("add", "add_missing")])
        problems = check_task(task, LocalExecutor())
        self.assertEqual(len(problems), 1)
        self.assertIn("fails before any patch", problems[0])

    def test_tests_that_cannot_start_are_a_problem(self) -> None:
        task = self.task(command=[str(self.root / "no-such-python"), "{test}"])
        problems = check_task(task, LocalExecutor())
        self.assertEqual(len(problems), 1)
        self.assertIn("unrunnable", problems[0])


@NEEDS_GIT
class AttemptRunTests(Workspace):
    def attempts(self) -> list[Attempt]:
        return [
            Attempt("fix-add", 1, "patch", BREAKS, None, None),
            Attempt("fix-add", 0, "patch", GOOD, None, None),
        ]

    def test_attempts_run_in_a_stable_order_and_keep_their_seed(self) -> None:
        tasks = {"fix-add": self.task()}
        results, missing = run_attempts(tasks, self.attempts(), LocalExecutor())
        self.assertEqual(missing, 0)
        self.assertEqual(
            [(result.task_id, result.seed, result.outcome) for result in results],
            [("fix-add", 0, "resolved"), ("fix-add", 1, "regression")],
        )

    def test_an_attempt_for_a_task_that_does_not_exist_is_an_error(self) -> None:
        with self.assertRaises(InputError) as raised:
            run_attempts(
                {"fix-add": self.task()},
                [Attempt("other", 0, "patch", GOOD, None, None)],
                LocalExecutor(),
            )
        self.assertIn("'other'", str(raised.exception))

    def test_an_attempt_of_the_wrong_kind_is_an_error(self) -> None:
        wrong = Attempt("fix-add", 0, "diagnosis", None, None, None)
        with self.assertRaises(InputError) as raised:
            run_attempts({"fix-add": self.task()}, [wrong], LocalExecutor())
        self.assertIn("diagnosis attempt for a patch task", str(raised.exception))

    def test_missing_attempts_are_an_error_unless_partial_scoring_is_asked_for(self) -> None:
        tasks = {"fix-add": self.task("fix-add"), "fix-add-2": self.task("fix-add-2")}
        attempts = [Attempt("fix-add", 0, "patch", GOOD, None, None)]
        with self.assertRaises(InputError) as raised:
            run_attempts(tasks, attempts, LocalExecutor())
        self.assertIn("1 attempts are missing", str(raised.exception))
        self.assertIn("fix-add-2 seed 0", str(raised.exception))
        results, missing = run_attempts(tasks, attempts, LocalExecutor(), allow_partial=True)
        self.assertEqual((len(results), missing), (1, 1))

    def test_every_seed_must_cover_every_task(self) -> None:
        tasks = {"fix-add": self.task("fix-add"), "fix-add-2": self.task("fix-add-2")}
        attempts = [
            Attempt("fix-add", 0, "patch", GOOD, None, None),
            Attempt("fix-add-2", 0, "patch", GOOD, None, None),
            Attempt("fix-add", 1, "patch", GOOD, None, None),
        ]
        with self.assertRaises(InputError) as raised:
            run_attempts(tasks, attempts, LocalExecutor())
        self.assertIn("fix-add-2 seed 1", str(raised.exception))


if __name__ == "__main__":
    unittest.main()
