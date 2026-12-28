import unittest

from sysora_ml.lmeval import PatchRefusedError, inspect_patch
from sysora_ml.lmeval.patch import MAXIMUM_PATCH_BYTES, safe_path
from test_lmeval_builders import BREAKS, ESCAPES, GOOD, TOUCHES_TESTS


def header(old: str, new: str | None = None) -> str:
    new = old if new is None else new
    return f"diff --git a/{old} b/{new}\n--- a/{old}\n+++ b/{new}\n@@ -1 +1 @@\n-before\n+after\n"


def refusal(text: str, protected: tuple[str, ...] = ()) -> str:
    with unittest.TestCase().assertRaises(PatchRefusedError) as raised:
        inspect_patch(text, protected)
    return str(raised.exception)


class AcceptedPatchTests(unittest.TestCase):
    def test_a_normal_patch_lists_its_paths(self) -> None:
        self.assertEqual(inspect_patch(GOOD).paths, ("calc.py",))

    def test_several_files_and_nested_directories_are_fine(self) -> None:
        text = header("src/pkg/a.py") + header("docs/readme.md") + header("src/pkg/a.py")
        self.assertEqual(inspect_patch(text).paths, ("src/pkg/a.py", "docs/readme.md"))

    def test_a_new_file_and_a_deleted_file_use_the_null_device(self) -> None:
        created = (
            "diff --git a/new.txt b/new.txt\nnew file mode 100644\n--- /dev/null\n"
            "+++ b/new.txt\n@@ -0,0 +1 @@\n+hello\n"
        )
        removed = (
            "diff --git a/old.txt b/old.txt\ndeleted file mode 100644\n--- a/old.txt\n"
            "+++ /dev/null\n@@ -1 +0,0 @@\n-bye\n"
        )
        self.assertEqual(inspect_patch(created).paths, ("new.txt",))
        self.assertEqual(inspect_patch(removed).paths, ("old.txt",))

    def test_a_rename_lists_both_paths(self) -> None:
        text = (
            "diff --git a/one.py b/two.py\nsimilarity index 100%\n"
            "rename from one.py\nrename to two.py\n"
        )
        self.assertEqual(inspect_patch(text).paths, ("one.py", "two.py"))

    def test_windows_line_endings_are_read(self) -> None:
        self.assertEqual(inspect_patch(GOOD.replace("\n", "\r\n")).paths, ("calc.py",))

    def test_a_time_stamp_after_a_tab_is_ignored(self) -> None:
        text = (
            "--- a/calc.py\t2026-12-18 10:00:00\n+++ b/calc.py\t2026-12-18 10:00:01\n@@ -1 +1 @@\n"
        )
        self.assertEqual(inspect_patch(text).paths, ("calc.py",))


class RefusedPatchTests(unittest.TestCase):
    def test_a_path_that_leaves_the_workspace_is_refused(self) -> None:
        self.assertIn("leaves the workspace", refusal(ESCAPES))
        self.assertIn("leaves the workspace", refusal(header("a/../../etc/passwd")))
        self.assertIn("leaves the workspace", refusal(header("a/./b")))

    def test_an_absolute_path_is_refused(self) -> None:
        text = "--- a//etc/passwd\n+++ b//etc/passwd\n@@ -1 +1 @@\n"
        self.assertIn("absolute", refusal(text))
        self.assertIn("absolute", refusal("rename to /etc/cron.d/job\n"))

    def test_the_git_directory_is_refused_in_any_case(self) -> None:
        for path in (".git/config", ".GIT/hooks/pre-commit", "sub/.git/config", ".Git"):
            with self.subTest(path):
                self.assertIn("touches .git", refusal(header(path)))

    def test_paths_that_a_shell_or_a_parser_could_misread_are_refused(self) -> None:
        for path in (
            '"quoted.py"',
            "with space.py",
            "back\\slash.py",
            "semi;colon.py",
            "ü.py",
            "a$b",
        ):
            with self.subTest(path):
                self.assertIn("not allowed", refusal(f"--- a/{path}\n+++ b/{path}\n@@ -1 +1 @@\n"))

    def test_a_header_without_a_prefix_is_refused(self) -> None:
        self.assertIn("does not start with a/ or b/", refusal("--- calc.py\n+++ calc.py\n"))

    def test_an_unreadable_git_header_is_refused(self) -> None:
        self.assertIn("cannot be read safely", refusal('diff --git "a/x y" "b/x y"\n'))
        self.assertIn("cannot be read safely", refusal("diff --git a/x\n"))

    def test_a_symbolic_link_is_refused(self) -> None:
        for line in (
            "new file mode 120000",
            "old mode 120000",
            "new mode 120000",
            "deleted file mode 120000",
            "index 0123abc..4567def 120000",
        ):
            with self.subTest(line):
                self.assertIn("symbolic link", refusal(f"diff --git a/l b/l\n{line}\n"))

    def test_binary_data_is_refused(self) -> None:
        self.assertIn("binary", refusal("diff --git a/x b/x\nGIT binary patch\nliteral 3\n"))
        self.assertIn("binary", refusal("Binary files a/x and b/x differ\n"))

    def test_empty_oversized_and_nul_patches_are_refused(self) -> None:
        self.assertIn("empty", refusal(""))
        self.assertIn("empty", refusal("   \n\n"))
        self.assertIn("larger than", refusal("a" * (MAXIMUM_PATCH_BYTES + 1)))
        self.assertIn("NUL", refusal(GOOD + "\0"))

    def test_too_many_files_are_refused(self) -> None:
        text = "".join(header(f"f{number}.py") for number in range(300))
        self.assertIn("more than 256 files", refusal(text))

    def test_a_protected_path_cannot_be_touched(self) -> None:
        message = refusal(TOUCHES_TESTS, ("tests/test_calc.py",))
        self.assertIn("protected path 'tests/test_calc.py'", message)

    def test_a_protected_path_that_is_not_touched_is_fine(self) -> None:
        self.assertEqual(inspect_patch(BREAKS, ("tests/test_calc.py",)).paths, ("calc.py",))

    def test_a_rename_onto_a_protected_path_is_refused(self) -> None:
        text = "diff --git a/x.py b/y.py\nrename from x.py\nrename to y.py\n"
        self.assertIn("protected", refusal(text, ("y.py",)))


class PathTests(unittest.TestCase):
    def test_safe_paths_come_back_unchanged(self) -> None:
        self.assertEqual(safe_path("a/b/c.py"), "a/b/c.py")

    def test_unsafe_paths_raise(self) -> None:
        for path in ("", "/x", "a//b", "a/../b", "..", ".git", "a/ b"):
            with self.subTest(path), self.assertRaises(PatchRefusedError):
                safe_path(path)


if __name__ == "__main__":
    unittest.main()
