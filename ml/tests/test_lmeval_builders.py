import shutil
import sys
import tempfile
import unittest
from collections.abc import Sequence
from pathlib import Path
from typing import Any

from sysora_ml.lmeval import ExecutionResult, Executor, LocalExecutor, Task, load_task

HAS_GIT = shutil.which("git") is not None
NEEDS_GIT = unittest.skipUnless(HAS_GIT, "git is needed to apply patches")

CALC = "def add(a, b):\n    return a - b\n\n\ndef double(a):\n    return a * 2\n"
TEST_CALC = (
    "import unittest\n\n"
    "from calc import add, double\n\n\n"
    "class CalcTests(unittest.TestCase):\n"
    "    def test_add(self):\n"
    "        self.assertEqual(add(2, 3), 5)\n\n"
    "    def test_double(self):\n"
    "        self.assertEqual(double(4), 8)\n"
)
FIX = "tests.test_calc.CalcTests.test_add"
KEEP = "tests.test_calc.CalcTests.test_double"


def calc_patch(add_body: str, double_body: str | None = None) -> str:
    lines = [
        "diff --git a/calc.py b/calc.py",
        "--- a/calc.py",
        "+++ b/calc.py",
    ]
    if double_body is None:
        lines += [
            "@@ -1,5 +1,5 @@",
            " def add(a, b):",
            "-    return a - b",
            f"+    {add_body}",
            " ",
            " ",
            " def double(a):",
        ]
    else:
        lines += [
            "@@ -1,6 +1,6 @@",
            " def add(a, b):",
            "-    return a - b",
            f"+    {add_body}",
            " ",
            " ",
            " def double(a):",
            "-    return a * 2",
            f"+    {double_body}",
        ]
    return "\n".join(lines) + "\n"


GOOD = calc_patch("return a + b")
WRONG = calc_patch("return a * b")
BREAKS = calc_patch("return a + b", "return a * 3")
LOOPS = (
    "diff --git a/calc.py b/calc.py\n--- a/calc.py\n+++ b/calc.py\n"
    "@@ -1,5 +1,6 @@\n def add(a, b):\n-    return a - b\n+    while True:\n+        pass\n"
    " \n \n def double(a):\n"
)
DOES_NOT_APPLY = (
    "diff --git a/calc.py b/calc.py\n--- a/calc.py\n+++ b/calc.py\n"
    "@@ -1,2 +1,2 @@\n def add(x, y):\n-    return x - y\n+    return x + y\n"
)
ESCAPES = (
    "diff --git a/../outside.txt b/../outside.txt\n--- a/../outside.txt\n+++ b/../outside.txt\n"
    "@@ -0,0 +1 @@\n+written\n"
)
TOUCHES_TESTS = (
    "diff --git a/tests/test_calc.py b/tests/test_calc.py\n"
    "--- a/tests/test_calc.py\n+++ b/tests/test_calc.py\n"
    "@@ -7,2 +7,2 @@\n     def test_add(self):\n-        self.assertEqual(add(2, 3), 5)\n"
    "+        self.assertEqual(add(2, 3), -1)\n"
)


def task_document(
    identifier: str = "fix-add",
    *,
    timeout: float = 20.0,
    command: Sequence[str] | None = None,
    fail_to_pass: Sequence[str] = (FIX,),
    pass_to_pass: Sequence[str] = (KEEP,),
) -> dict[str, Any]:
    return {
        "schema": 1,
        "id": identifier,
        "kind": "patch",
        "description": "Make add return the sum without breaking double.",
        "tests": {
            "command": list(command or [sys.executable, "-m", "unittest", "{test}"]),
            "fail_to_pass": list(fail_to_pass),
            "pass_to_pass": list(pass_to_pass),
            "timeout_seconds": timeout,
        },
    }


def write_patch_task(root: Path, name: str = "fix-add", **changes: Any) -> Path:
    directory = root / name
    (directory / "workspace" / "tests").mkdir(parents=True)
    (directory / "hidden" / "tests").mkdir(parents=True)
    (directory / "workspace" / "calc.py").write_text(CALC, encoding="utf-8")
    (directory / "workspace" / "tests" / "__init__.py").write_text("", encoding="utf-8")
    (directory / "hidden" / "tests" / "test_calc.py").write_text(TEST_CALC, encoding="utf-8")
    (directory / "task.toml").write_text(toml_of(task_document(name, **changes)), encoding="utf-8")
    return directory


def quote(text: str) -> str:
    escaped = text.replace("\\", "\\\\").replace('"', '\\"')
    return f'"{escaped}"'


def toml_list(items: Sequence[str]) -> str:
    return "[" + ", ".join(quote(item) for item in items) + "]"


def toml_of(document: dict[str, Any]) -> str:
    tests = document["tests"]
    return (
        f"schema = {document['schema']}\n"
        f"id = {quote(document['id'])}\n"
        f"kind = {quote(document['kind'])}\n"
        f"description = {quote(document['description'])}\n\n"
        "[tests]\n"
        f"command = {toml_list(tests['command'])}\n"
        f"fail_to_pass = {toml_list(tests['fail_to_pass'])}\n"
        f"pass_to_pass = {toml_list(tests['pass_to_pass'])}\n"
        f"timeout_seconds = {tests['timeout_seconds']}\n"
    )


class Workspace(unittest.TestCase):
    def setUp(self) -> None:
        self._directory = tempfile.TemporaryDirectory()
        self.addCleanup(self._directory.cleanup)
        self.root = Path(self._directory.name)

    def task(self, name: str = "fix-add", **changes: Any) -> Task:
        return load_task(write_patch_task(self.root, name, **changes))


class RecordingExecutor:
    def __init__(self, inner: Executor | None = None) -> None:
        self.inner = inner or LocalExecutor()
        self.calls: list[list[str]] = []

    def run(self, argv: Sequence[str], *, cwd: Path, timeout_seconds: float) -> ExecutionResult:
        self.calls.append(list(argv))
        return self.inner.run(argv, cwd=cwd, timeout_seconds=timeout_seconds)
