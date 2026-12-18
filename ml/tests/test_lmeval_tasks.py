import copy
import json
import os
import tempfile
import unittest
from pathlib import Path
from typing import Any

from sysora_ml.lmeval import (
    AttemptError,
    TaskError,
    load_task,
    load_tasks,
    parse_attempt,
    parse_task,
    read_attempts,
)
from sysora_ml.lmeval.attempt import MAXIMUM_LINE_BYTES
from test_lmeval_builders import FIX, KEEP, Workspace, task_document, write_patch_task

TIMELINE = """
schema = 1

[tolerance]
before_seconds = 10
after_seconds = 20

[[fault]]
id = "leak-1"
mechanism = "memory_leak"
onset = 1000
end = 5000
domains = ["memory"]
entities = ["proc:worker-2", "proc:worker-1"]
"""


def problem_of(document: dict[str, Any], directory: Path) -> str:
    with unittest.TestCase().assertRaises(TaskError) as raised:
        parse_task(document, directory)
    return str(raised.exception)


class PatchTaskTests(Workspace):
    def directory(self) -> Path:
        return write_patch_task(self.root)

    def test_a_valid_patch_task_is_read(self) -> None:
        task = load_task(self.directory())
        self.assertEqual((task.id, task.kind), ("fix-add", "patch"))
        assert task.tests is not None
        self.assertEqual(task.tests.fail_to_pass, (FIX,))
        self.assertEqual(task.tests.pass_to_pass, (KEEP,))
        self.assertEqual(task.tests.timeout_seconds, 20.0)
        self.assertEqual(task.tests.argv(FIX)[-1], FIX)
        self.assertEqual(task.workspace, self.root / "fix-add" / "workspace")
        self.assertEqual(task.hidden, self.root / "fix-add" / "hidden")
        self.assertIsNone(task.truth)

    def test_a_json_task_is_read_like_a_toml_one(self) -> None:
        directory = self.directory()
        (directory / "task.toml").unlink()
        (directory / "task.json").write_text(json.dumps(task_document()), encoding="utf-8")
        self.assertEqual(load_task(directory).id, "fix-add")

    def test_both_files_or_neither_is_an_error(self) -> None:
        directory = self.directory()
        (directory / "task.json").write_text("{}", encoding="utf-8")
        with self.assertRaises(TaskError):
            load_task(directory)
        (directory / "task.json").unlink()
        (directory / "task.toml").unlink()
        with self.assertRaises(TaskError):
            load_task(directory)

    def test_the_hidden_directory_is_optional(self) -> None:
        directory = self.directory()
        for path in sorted((directory / "hidden").rglob("*"), reverse=True):
            path.unlink() if path.is_file() else path.rmdir()
        (directory / "hidden").rmdir()
        self.assertIsNone(load_task(directory).hidden)

    def test_a_missing_workspace_is_an_error(self) -> None:
        directory = self.directory()
        for path in sorted((directory / "workspace").rglob("*"), reverse=True):
            path.unlink() if path.is_file() else path.rmdir()
        (directory / "workspace").rmdir()
        with self.assertRaises(TaskError) as raised:
            load_task(directory)
        self.assertIn("needs a workspace directory", str(raised.exception))

    def test_a_symbolic_link_in_the_workspace_is_refused(self) -> None:
        directory = self.directory()
        os.symlink("/etc/hostname", directory / "workspace" / "link")
        with self.assertRaises(TaskError) as raised:
            load_task(directory)
        self.assertIn("symbolic link", str(raised.exception))

    def test_a_git_entry_in_the_workspace_is_refused(self) -> None:
        directory = self.directory()
        (directory / "workspace" / ".git").mkdir()
        with self.assertRaises(TaskError) as raised:
            load_task(directory)
        self.assertIn(".git", str(raised.exception))

    def test_the_error_names_the_task_directory(self) -> None:
        directory = self.directory()
        (directory / "task.toml").write_text("schema = [", encoding="utf-8")
        with self.assertRaises(TaskError) as raised:
            load_task(directory)
        self.assertTrue(str(raised.exception).startswith("fix-add: "))


class ValidationTests(Workspace):
    count = 0

    def check(self, mutate: Any) -> str:
        self.count = getattr(self, "count", 0) + 1
        directory = write_patch_task(self.root, f"task-{self.count}")
        document = task_document()
        mutate(document)
        return problem_of(document, directory)

    def test_the_command_must_be_a_list_never_a_string(self) -> None:
        message = self.check(lambda d: d["tests"].update(command="python -m unittest {test}"))
        self.assertIn("never a shell string", message)

    def test_the_command_cannot_start_a_shell(self) -> None:
        message = self.check(lambda d: d["tests"].update(command=["sh", "-c", "{test}"]))
        self.assertIn("shell", message)

    def test_the_command_needs_the_placeholder_in_an_argument(self) -> None:
        self.assertIn("{test}", self.check(lambda d: d["tests"].update(command=["python", "-m"])))
        self.assertIn(
            "cannot take its program",
            self.check(lambda d: d["tests"].update(command=["{test}", "{test}"])),
        )

    def test_the_command_must_hold_plain_strings(self) -> None:
        self.assertIn("must be", self.check(lambda d: d["tests"].update(command=["python", 1])))
        self.assertIn("must not be empty", self.check(lambda d: d["tests"].update(command=[])))

    def test_test_ids_must_be_plain_and_cannot_look_like_options(self) -> None:
        for name in ("-k", "a b", "a;b", "$(x)", "a\nb", "", "x" * 201):
            with self.subTest(name):
                message = self.check(lambda d, n=name: d["tests"].update(fail_to_pass=[n]))
                self.assertTrue(message)

    def test_a_test_cannot_be_in_both_lists_or_twice(self) -> None:
        both = self.check(lambda d: d["tests"].update(pass_to_pass=[FIX]))
        self.assertIn("both fail_to_pass and pass_to_pass", both)
        twice = self.check(lambda d: d["tests"].update(fail_to_pass=[FIX, FIX]))
        self.assertIn("must not repeat", twice)

    def test_a_task_needs_something_to_fix(self) -> None:
        self.assertIn("must not be empty", self.check(lambda d: d["tests"].update(fail_to_pass=[])))

    def test_the_number_of_tests_is_bounded(self) -> None:
        many = [f"tests.t{number}" for number in range(201)]
        self.assertIn("more than 200", self.check(lambda d: d["tests"].update(fail_to_pass=many)))

    def test_the_timeout_is_bounded_and_defaults(self) -> None:
        self.assertIn("at most 600", self.check(lambda d: d["tests"].update(timeout_seconds=601)))
        self.assertIn("above 0", self.check(lambda d: d["tests"].update(timeout_seconds=0)))
        directory = write_patch_task(self.root, "other")
        document = task_document("other")
        del document["tests"]["timeout_seconds"]
        found = parse_task(document, directory)
        assert found.tests is not None
        self.assertEqual(found.tests.timeout_seconds, 30.0)

    def test_unknown_keys_are_refused_at_every_level(self) -> None:
        self.assertIn("extra is not a known key", self.check(lambda d: d.update(extra=1)))
        self.assertIn(
            "tests.extra is not a known key", self.check(lambda d: d["tests"].update(extra=1))
        )

    def test_the_schema_and_the_kind_are_checked(self) -> None:
        self.assertIn("supports 1", self.check(lambda d: d.update(schema=2)))
        self.assertIn(
            "kind must be one of patch, diagnosis", self.check(lambda d: d.update(kind="x"))
        )

    def test_the_id_must_be_a_plain_name(self) -> None:
        self.assertIn("plain name", self.check(lambda d: d.update(id="../x")))

    def test_a_patch_task_cannot_carry_a_diagnosis_table(self) -> None:
        self.assertIn("diagnosis is not a known key", self.check(lambda d: d.update(diagnosis={})))

    def test_a_document_that_is_not_a_table_is_refused(self) -> None:
        with self.assertRaises(TaskError):
            parse_task(["not", "a", "table"], self.root)

    def test_the_document_is_not_changed_by_parsing(self) -> None:
        directory = write_patch_task(self.root, "keep")
        document = task_document("keep")
        before = copy.deepcopy(document)
        parse_task(document, directory)
        self.assertEqual(document, before)


class DiagnosisTaskTests(Workspace):
    def write(self, table: dict[str, Any], timeline: str | None = TIMELINE) -> Path:
        directory = self.root / "diag"
        directory.mkdir(exist_ok=True)
        if timeline is not None:
            (directory / "timeline.toml").write_text(timeline, encoding="utf-8")
        document = {"schema": 1, "id": "diag-1", "kind": "diagnosis", "description": "Why?"}
        (directory / "task.json").write_text(
            json.dumps({**document, "diagnosis": table}), encoding="utf-8"
        )
        return directory

    def test_the_truth_can_come_from_a_fault_timeline(self) -> None:
        directory = self.write(
            {"expect": "diagnosis", "timeline": "timeline.toml", "fault": "leak-1"}
        )
        task = load_task(directory)
        assert task.truth is not None
        self.assertEqual(task.truth.mechanism, "memory_leak")
        self.assertEqual(task.truth.culprits, ("proc:worker-1", "proc:worker-2"))
        self.assertIsNone(task.tests)
        self.assertIsNone(task.workspace)

    def test_the_truth_can_be_given_directly(self) -> None:
        directory = self.write(
            {"expect": "diagnosis", "mechanism": "disk_fill", "culprits": ["fs:/data", "fs:/"]},
            timeline=None,
        )
        task = load_task(directory)
        assert task.truth is not None
        self.assertEqual(
            (task.truth.mechanism, task.truth.culprits), ("disk_fill", ("fs:/", "fs:/data"))
        )

    def test_a_fault_free_window_expects_an_abstention(self) -> None:
        task = load_task(self.write({"expect": "abstain"}, timeline=None))
        assert task.truth is not None
        self.assertEqual(
            (task.truth.expect, task.truth.mechanism, task.truth.culprits), ("abstain", "", ())
        )

    def test_an_abstention_cannot_name_a_mechanism(self) -> None:
        directory = self.write({"expect": "abstain", "mechanism": "x"}, timeline=None)
        with self.assertRaises(TaskError) as raised:
            load_task(directory)
        self.assertIn("mechanism is not a known key", str(raised.exception))

    def test_a_timeline_and_explicit_values_cannot_be_mixed(self) -> None:
        directory = self.write(
            {
                "expect": "diagnosis",
                "timeline": "timeline.toml",
                "fault": "leak-1",
                "mechanism": "memory_leak",
                "culprits": ["a"],
            }
        )
        with self.assertRaises(TaskError) as raised:
            load_task(directory)
        self.assertIn("either a timeline or explicit values", str(raised.exception))

    def test_a_missing_fault_a_bad_timeline_and_an_escaping_path_are_refused(self) -> None:
        cases = {
            "lacks": {"expect": "diagnosis", "timeline": "timeline.toml", "fault": "nope"},
            "not a file": {"expect": "diagnosis", "timeline": "missing.toml", "fault": "leak-1"},
            "leaves the workspace": {
                "expect": "diagnosis",
                "timeline": "../timeline.toml",
                "fault": "leak-1",
            },
        }
        for fragment, table in cases.items():
            with self.subTest(fragment):
                directory = self.write(table)
                with self.assertRaises(TaskError) as raised:
                    load_task(directory)
                self.assertIn(fragment, str(raised.exception))

    def test_a_timeline_that_cannot_be_read_is_refused(self) -> None:
        directory = self.write(
            {"expect": "diagnosis", "timeline": "timeline.toml", "fault": "leak-1"},
            timeline="schema = [",
        )
        with self.assertRaises(TaskError):
            load_task(directory)

    def test_a_diagnosis_needs_a_mechanism_and_a_culprit(self) -> None:
        directory = self.write(
            {"expect": "diagnosis", "mechanism": "x", "culprits": []}, timeline=None
        )
        with self.assertRaises(TaskError):
            load_task(directory)


class TaskSetTests(Workspace):
    def test_every_task_directory_is_loaded_and_ids_are_unique(self) -> None:
        write_patch_task(self.root, "one")
        write_patch_task(self.root, "two")
        self.assertEqual(sorted(load_tasks(self.root)), ["one", "two"])

    def test_a_repeated_id_is_an_error(self) -> None:
        write_patch_task(self.root, "one")
        directory = write_patch_task(self.root, "two")
        text = (directory / "task.toml").read_text(encoding="utf-8")
        (directory / "task.toml").write_text(
            text.replace('id = "two"', 'id = "one"'), encoding="utf-8"
        )
        with self.assertRaises(TaskError) as raised:
            load_tasks(self.root)
        self.assertIn("used twice", str(raised.exception))

    def test_a_directory_without_tasks_or_a_file_is_an_error(self) -> None:
        with self.assertRaises(TaskError):
            load_tasks(self.root)
        with self.assertRaises(TaskError):
            load_tasks(self.root / "missing")


def attempt_document(**changes: Any) -> dict[str, Any]:
    document: dict[str, Any] = {
        "schema": 1,
        "task_id": "fix-add",
        "seed": 0,
        "kind": "patch",
        "patch": "diff --git a/x b/x\n",
    }
    document.update(changes)
    return document


def attempt_problem(document: dict[str, Any]) -> str:
    with unittest.TestCase().assertRaises(AttemptError) as raised:
        parse_attempt(document)
    return str(raised.exception)


class AttemptTests(unittest.TestCase):
    def test_a_patch_attempt_is_read(self) -> None:
        found = parse_attempt(attempt_document(tool_calls={"total": 5, "valid": 4}))
        self.assertEqual((found.task_id, found.seed, found.kind), ("fix-add", 0, "patch"))
        self.assertEqual(found.patch, "diff --git a/x b/x\n")
        assert found.tool_calls is not None
        self.assertEqual((found.tool_calls.total, found.tool_calls.valid), (5, 4))

    def test_tool_calls_are_optional_and_never_zero_when_absent(self) -> None:
        self.assertIsNone(parse_attempt(attempt_document()).tool_calls)

    def test_valid_tool_calls_cannot_exceed_the_total(self) -> None:
        self.assertIn(
            "cannot be more than total",
            attempt_problem(attempt_document(tool_calls={"total": 1, "valid": 2})),
        )

    def test_a_diagnosis_attempt_is_read(self) -> None:
        document = {
            "schema": 1,
            "task_id": "d",
            "seed": 3,
            "kind": "diagnosis",
            "diagnosis": {"abstain": False, "mechanism": "memory_leak", "culprits": ["a", "b"]},
        }
        found = parse_attempt(document)
        assert found.diagnosis is not None
        self.assertEqual(
            (found.diagnosis.abstain, found.diagnosis.mechanism, found.diagnosis.culprits),
            (False, "memory_leak", ("a", "b")),
        )
        self.assertIsNone(found.patch)

    def test_an_abstention_names_nothing_and_a_diagnosis_names_a_mechanism(self) -> None:
        base = {"schema": 1, "task_id": "d", "seed": 0, "kind": "diagnosis"}
        self.assertTrue(parse_attempt({**base, "diagnosis": {"abstain": True}}).diagnosis)
        self.assertIn(
            "cannot abstain and also name",
            attempt_problem({**base, "diagnosis": {"abstain": True, "mechanism": "x"}}),
        )
        self.assertIn(
            "needs a mechanism, or abstain",
            attempt_problem({**base, "diagnosis": {"abstain": False}}),
        )

    def test_unknown_keys_and_wrong_types_are_refused(self) -> None:
        self.assertIn("extra is not a known key", attempt_problem(attempt_document(extra=1)))
        self.assertIn("seed must be an integer", attempt_problem(attempt_document(seed="0")))
        self.assertIn("seed must be from 0 to", attempt_problem(attempt_document(seed=-1)))
        self.assertIn("patch must be a string", attempt_problem(attempt_document(patch=1)))
        self.assertIn("plain name", attempt_problem(attempt_document(task_id="../x")))
        self.assertIn("supports 1", attempt_problem(attempt_document(schema=2)))

    def test_a_patch_attempt_cannot_carry_a_diagnosis(self) -> None:
        self.assertIn(
            "diagnosis is not a known key", attempt_problem(attempt_document(diagnosis={}))
        )


class AttemptFileTests(unittest.TestCase):
    def setUp(self) -> None:
        self._directory = tempfile.TemporaryDirectory()
        self.addCleanup(self._directory.cleanup)
        self.root = Path(self._directory.name)

    def write(self, text: str | bytes) -> Path:
        path = self.root / "attempts.jsonl"
        if isinstance(text, bytes):
            path.write_bytes(text)
        else:
            path.write_text(text, encoding="utf-8")
        return path

    def line(self, **changes: Any) -> str:
        return json.dumps(attempt_document(**changes)) + "\n"

    def test_lines_are_read_in_order_and_blank_lines_are_skipped(self) -> None:
        path = self.write(self.line() + "\n" + self.line(seed=1))
        self.assertEqual([found.seed for found in read_attempts(path)], [0, 1])

    def test_an_error_names_its_line(self) -> None:
        path = self.write(self.line() + "{oops\n")
        with self.assertRaises(AttemptError) as raised:
            read_attempts(path)
        self.assertTrue(str(raised.exception).startswith("line 2: is not valid JSON"))
        path = self.write(self.line() + self.line(seed=-3))
        with self.assertRaises(AttemptError) as raised:
            read_attempts(path)
        self.assertTrue(str(raised.exception).startswith("line 2: seed must be"))

    def test_the_same_task_and_seed_twice_is_refused(self) -> None:
        with self.assertRaises(AttemptError) as raised:
            read_attempts(self.write(self.line() + self.line()))
        self.assertIn("repeats the attempt of 'fix-add' with seed 0", str(raised.exception))

    def test_duplicate_keys_constants_and_bad_bytes_are_refused(self) -> None:
        for text in (
            b'{"schema": 1, "schema": 1}\n',
            b'{"schema": NaN}\n',
            b"\xff\xfe\n",
        ):
            with self.subTest(text), self.assertRaises(AttemptError):
                read_attempts(self.write(text))

    def test_a_line_longer_than_the_limit_is_refused_without_reading_it_all(self) -> None:
        with self.assertRaises(AttemptError) as raised:
            read_attempts(self.write(b"x" * (MAXIMUM_LINE_BYTES + 10) + b"\n"))
        self.assertIn("is longer than", str(raised.exception))

    def test_an_empty_or_missing_file_is_refused(self) -> None:
        with self.assertRaises(AttemptError):
            read_attempts(self.write(""))
        with self.assertRaises(AttemptError):
            read_attempts(self.root / "missing.jsonl")


if __name__ == "__main__":
    unittest.main()
