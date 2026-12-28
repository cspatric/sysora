import ast
import os
import sys
import tempfile
import time
import unittest
from pathlib import Path
from typing import Any, cast
from unittest import mock

from sysora_ml.lmeval import ExecutionResult, ExecutorError, LocalExecutor
from sysora_ml.lmeval.executor import check_argv

PYTHON = sys.executable


def program(source: str) -> list[str]:
    return [PYTHON, "-c", source]


class ExecutorCase(unittest.TestCase):
    def setUp(self) -> None:
        self._directory = tempfile.TemporaryDirectory()
        self.addCleanup(self._directory.cleanup)
        self.root = Path(self._directory.name)
        self.executor = LocalExecutor()

    def run_program(
        self, source: str, timeout: float = 20.0, executor: LocalExecutor | None = None
    ) -> ExecutionResult:
        return (executor or self.executor).run(
            program(source), cwd=self.root, timeout_seconds=timeout
        )


class OutcomeTests(ExecutorCase):
    def test_a_program_that_succeeds_has_exit_code_zero_and_its_output(self) -> None:
        result = self.run_program("print('hello')")
        self.assertTrue(result.passed)
        self.assertEqual((result.exit_code, result.timed_out, result.started), (0, False, True))
        self.assertEqual(result.output, "hello\n")
        self.assertFalse(result.output_truncated)

    def test_a_failing_program_keeps_its_exit_code(self) -> None:
        result = self.run_program("import sys; sys.exit(3)")
        self.assertEqual(result.exit_code, 3)
        self.assertFalse(result.passed)

    def test_standard_error_is_part_of_the_output(self) -> None:
        result = self.run_program("import sys; sys.stderr.write('oops')")
        self.assertEqual(result.output, "oops")

    def test_a_missing_program_is_not_started_and_never_passes(self) -> None:
        result = self.executor.run(
            [str(self.root / "no-such-program")], cwd=self.root, timeout_seconds=5
        )
        self.assertFalse(result.started)
        self.assertFalse(result.passed)
        self.assertIsNone(result.exit_code)
        self.assertIn("FileNotFoundError", result.launch_error or "")

    def test_the_standard_input_is_empty(self) -> None:
        result = self.run_program("import sys; print(repr(sys.stdin.read()))")
        self.assertEqual(result.output, "''\n")

    def test_the_program_runs_in_the_given_directory(self) -> None:
        result = self.run_program("import os; open('made.txt', 'w').close(); print(os.getcwd())")
        self.assertEqual(Path(result.output.strip()).resolve(), self.root.resolve())
        self.assertTrue((self.root / "made.txt").exists())


class TimeoutTests(ExecutorCase):
    def test_a_program_that_runs_too_long_is_killed_and_flagged(self) -> None:
        started = time.monotonic()
        result = self.run_program("import time; time.sleep(60)", timeout=0.4)
        self.assertTrue(result.timed_out)
        self.assertIsNone(result.exit_code)
        self.assertFalse(result.passed)
        self.assertLess(time.monotonic() - started, 10)

    def test_a_program_that_never_writes_still_times_out(self) -> None:
        result = self.run_program("while True: pass", timeout=0.4)
        self.assertTrue(result.timed_out)

    def test_children_of_the_program_are_killed_with_it(self) -> None:
        source = (
            "import subprocess, sys, time\n"
            "subprocess.Popen([sys.executable, '-c', "
            '\'import time; time.sleep(1.0); open("marker", "w").close()\'])\n'
            "time.sleep(60)\n"
        )
        result = self.run_program(source, timeout=0.3)
        self.assertTrue(result.timed_out)
        time.sleep(1.6)
        self.assertFalse((self.root / "marker").exists())

    def test_a_program_that_closes_its_output_and_keeps_running_times_out(self) -> None:
        result = self.run_program("import os, time; os.close(1); os.close(2); time.sleep(60)", 0.5)
        self.assertTrue(result.timed_out)

    def test_the_timeout_must_be_positive(self) -> None:
        with self.assertRaises(ExecutorError):
            self.executor.run(program("pass"), cwd=self.root, timeout_seconds=0)


class OutputCapTests(ExecutorCase):
    def test_output_past_the_cap_is_cut_and_the_program_is_stopped(self) -> None:
        capped = LocalExecutor(max_output_bytes=1_000)
        source = (
            "import sys\nwhile True:\n    sys.stdout.write('x' * 4096)\n    sys.stdout.flush()\n"
        )
        started = time.monotonic()
        result = self.run_program(source, executor=capped)
        self.assertTrue(result.output_truncated)
        self.assertEqual(len(result.output), 1_000)
        self.assertFalse(result.passed)
        self.assertIsNone(result.exit_code)
        self.assertLess(time.monotonic() - started, 10)

    def test_output_that_fits_is_complete(self) -> None:
        capped = LocalExecutor(max_output_bytes=100)
        result = self.run_program("print('y' * 99)", executor=capped)
        self.assertFalse(result.output_truncated)
        self.assertEqual(len(result.output), 100)

    def test_the_cap_must_be_positive(self) -> None:
        with self.assertRaises(ExecutorError):
            LocalExecutor(max_output_bytes=0)


class IsolationTests(ExecutorCase):
    def test_the_environment_is_scrubbed(self) -> None:
        with mock.patch.dict(
            os.environ, {"SYSORA_TEST_VALUE": "private", "PYTHONPATH": str(self.root)}
        ):
            result = self.run_program("import os; print(sorted(os.environ))")
        names = ast.literal_eval(result.output)
        self.assertNotIn("SYSORA_TEST_VALUE", names)
        self.assertNotIn("PYTHONPATH", names)
        self.assertEqual(
            set(names) - {"LC_CTYPE"},
            {
                "GIT_CEILING_DIRECTORIES",
                "GIT_CONFIG_GLOBAL",
                "GIT_CONFIG_NOSYSTEM",
                "HOME",
                "LANG",
                "LC_ALL",
                "PATH",
                "PYTHONDONTWRITEBYTECODE",
                "PYTHONHASHSEED",
                "PYTHONNOUSERSITE",
                "TMPDIR",
            },
        )

    def test_extra_environment_is_explicit(self) -> None:
        extra = LocalExecutor(extra_environment={"SYSORA_EXTRA": "1"})
        result = self.run_program("import os; print(os.environ['SYSORA_EXTRA'])", executor=extra)
        self.assertEqual(result.output, "1\n")

    def test_home_and_temporary_files_point_into_the_working_directory(self) -> None:
        result = self.run_program("import os; print(os.environ['HOME'], os.environ['TMPDIR'])")
        self.assertEqual(result.output.split(), [str(self.root), str(self.root)])

    def test_the_program_leads_its_own_process_group(self) -> None:
        result = self.run_program("import os; print(os.getpgid(0) == os.getpid())")
        self.assertEqual(result.output, "True\n")

    def test_arguments_are_never_read_by_a_shell(self) -> None:
        argument = "$(touch injected); touch injected2 && echo `id`"
        result = self.executor.run(
            [PYTHON, "-c", "import sys; print(sys.argv[1])", argument],
            cwd=self.root,
            timeout_seconds=10,
        )
        self.assertEqual(result.output, argument + "\n")
        self.assertEqual(sorted(path.name for path in self.root.iterdir()), [])


class ArgvTests(unittest.TestCase):
    def test_a_string_is_never_a_command(self) -> None:
        with self.assertRaises(ExecutorError) as raised:
            check_argv(cast(Any, "echo hello"))
        self.assertIn("never a shell string", str(raised.exception))

    def test_a_shell_is_refused_as_the_program(self) -> None:
        for name in ("sh", "bash", "/bin/sh", "/usr/bin/zsh", "dash"):
            with self.subTest(name), self.assertRaises(ExecutorError):
                check_argv([name, "-c", "true"])

    def test_malformed_commands_are_refused(self) -> None:
        for argv in ([], [""], ["python", ""], ["python", "a\0b"], ["python", "x" * 5000]):
            with self.subTest(argv=argv[:2]), self.assertRaises(ExecutorError):
                check_argv(argv)
        with self.assertRaises(ExecutorError):
            check_argv(["python", *["a"] * 300])

    def test_a_good_command_comes_back_as_a_list(self) -> None:
        self.assertEqual(check_argv(("python", "-m", "unittest")), ["python", "-m", "unittest"])


if __name__ == "__main__":
    unittest.main()
