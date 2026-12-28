import contextlib
import copy
import io
import json
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path
from typing import Any

from sysora_ml.cli import main
from sysora_ml.lm import gguf

FIXTURE = Path(__file__).parent / "fixtures" / "lm" / "gguf.toml"
PIN = "cecd4219456a60216d48268de6c8404e3834840c"
BLOB = "254c5fa3f83fbb3902457f177e6f6af65ffdc970"


def document(**changes: Any) -> dict[str, Any]:
    found = tomllib.loads(FIXTURE.read_text(encoding="utf-8"))
    for section, values in changes.items():
        if isinstance(values, dict):
            merged = copy.deepcopy(found[section])
            merged.update(values)
            found[section] = {key: item for key, item in merged.items() if item is not None}
        else:
            found[section] = values
    return found


def problems(**changes: Any) -> str:
    try:
        gguf.parse_gguf_config(document(**changes), Path("/work"))
    except gguf.GgufError as error:
        return str(error)
    return ""


def invoke(*arguments: str) -> tuple[int, str, str]:
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = main(list(arguments))
    return code, out.getvalue(), err.getvalue()


class BlobIds(unittest.TestCase):
    def test_known_git_blob_ids(self) -> None:
        self.assertEqual(gguf.blob_id(b""), "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391")
        self.assertEqual(gguf.blob_id(b"hello\n"), "ce013625030ba8dba906f756967f9e9ca394464a")


class Parsing(unittest.TestCase):
    def test_the_example_pin_reads(self) -> None:
        config = gguf.load_gguf_config(FIXTURE)
        self.assertEqual(config.converter.commit, PIN)
        self.assertEqual(config.converter.blob, BLOB)
        self.assertEqual(config.converter.script, "convert_hf_to_gguf.py")
        self.assertEqual(config.model.directory, FIXTURE.parent / "merged-model")
        self.assertEqual(config.base.license, "Apache-2.0")

    def test_branches_tags_and_short_shas_are_refused(self) -> None:
        for commit in ("master", "main", "b4000", PIN[:7], PIN.upper(), PIN + "0"):
            self.assertIn(
                "40-character lowercase commit id", problems(converter={"commit": commit}), commit
            )

    def test_the_blob_id_must_be_complete(self) -> None:
        self.assertIn("git blob id", problems(converter={"blob": BLOB[:8]}))

    def test_the_base_revision_must_be_complete(self) -> None:
        self.assertIn("40-character", problems(base_model={"revision": "main"}))

    def test_the_script_cannot_leave_the_repository(self) -> None:
        for script in ("../x.py", "/etc/x.py", "x.sh", "a b.py"):
            self.assertNotEqual(problems(converter={"script": script}), "", script)

    def test_the_repository_must_be_https(self) -> None:
        for url in ("http://github.com/a/b", "git@github.com:a/b", "https://github.com/a"):
            self.assertIn("repository", problems(converter={"repository": url}), url)

    def test_the_quantization_must_be_allowed(self) -> None:
        self.assertIn("quantization must be one of", problems(model={"quantization": "Q1_X"}))
        self.assertIn("outtype must be one of", problems(model={"outtype": "tq1_0"}))

    def test_the_output_must_be_a_gguf_file(self) -> None:
        self.assertIn("must end with .gguf", problems(model={"output": "out.bin"}))

    def test_programs_cannot_look_like_options_or_shell_text(self) -> None:
        for program in ("-c", "python3; rm -rf x", "a b"):
            self.assertIn("program name or path", problems(converter={"python": program}), program)

    def test_unknown_and_missing_keys_are_reported(self) -> None:
        self.assertIn("surprise is not a known key", problems(surprise=1))
        self.assertIn("converter.blob is required", problems(converter={"blob": None}))
        self.assertIn("base_model.license is required", problems(base_model={"license": None}))


class Argv(unittest.TestCase):
    def test_a_quantized_export_converts_then_quantizes(self) -> None:
        config = gguf.parse_gguf_config(document(), Path("/work"))
        convert = gguf.converter_argv(config, Path("convert.py"))
        self.assertEqual(
            convert,
            [
                "python3",
                "convert.py",
                "/work/merged-model",
                "--outfile",
                "/work/export/example.f16.gguf",
                "--outtype",
                "f16",
            ],
        )
        self.assertEqual(
            gguf.quantize_argv(config),
            [
                "llama-quantize",
                "/work/export/example.f16.gguf",
                "/work/export/example.gguf",
                "Q4_K_M",
            ],
        )

    def test_a_native_type_needs_no_quantize_step(self) -> None:
        config = gguf.parse_gguf_config(document(model={"quantization": "F16"}), Path("/work"))
        self.assertIsNone(gguf.quantize_argv(config))
        self.assertEqual(gguf.converter_argv(config, Path("c.py"))[4], "/work/export/example.gguf")

    def test_every_argument_is_a_separate_string(self) -> None:
        config = gguf.parse_gguf_config(document(), Path("/work with space"))
        for argv in (gguf.converter_argv(config, Path("c.py")), gguf.quantize_argv(config)):
            assert argv is not None
            self.assertTrue(all(isinstance(item, str) for item in argv))
        self.assertIn("/work with space/merged-model", gguf.converter_argv(config, Path("c.py")))

    def test_the_notice_carries_the_apache_obligations(self) -> None:
        text = gguf.notice_text(gguf.parse_gguf_config(document(), Path("/work")))
        for part in (
            "copy of the Apache-2.0 license",
            "copyright, patent, trademark and attribution notices",
            "NOTICE",
            "marking modified files",
            "no trademark rights",
            "example-org/example-model at revision 0123456789abcdef",
            PIN,
            "redistribute-bundle-or-publish-our-own-derivatives",
        ):
            self.assertIn(part, text)


class Converter(unittest.TestCase):
    def setUp(self) -> None:
        self.directory = tempfile.TemporaryDirectory()
        self.root = Path(self.directory.name)
        self.addCleanup(self.directory.cleanup)
        self.script = self.root / "convert.py"
        self.script.write_text(
            "import sys\nfrom pathlib import Path\n"
            "Path(sys.argv[sys.argv.index('--outfile') + 1]).write_bytes(b'gguf')\n",
            encoding="utf-8",
        )
        self.model = self.root / "model"
        self.model.mkdir()

    def config(self, **changes: Any) -> gguf.GgufConfig:
        base = document(
            converter={"blob": gguf.blob_id(self.script.read_bytes()), "python": sys.executable},
            model={
                "directory": str(self.model),
                "output": str(self.root / "out" / "m.gguf"),
                "quantization": "F16",
            },
        )
        for section, values in changes.items():
            base[section].update(values)
        return gguf.parse_gguf_config(base, self.root)

    def test_a_matching_copy_passes_and_a_changed_one_is_refused(self) -> None:
        config = self.config()
        self.assertEqual(gguf.check_converter(config, self.script), config.converter.blob)
        self.script.write_text("print('changed')\n", encoding="utf-8")
        with self.assertRaisesRegex(gguf.GgufError, "has the git blob id"):
            gguf.check_converter(config, self.script)

    def test_a_missing_copy_is_a_typed_error(self) -> None:
        with self.assertRaisesRegex(gguf.GgufError, "cannot be read"):
            gguf.check_converter(self.config(), self.root / "missing.py")

    def test_the_export_runs_the_converter_without_a_shell(self) -> None:
        steps = gguf.run_export(self.config(), self.script)
        self.assertEqual(len(steps), 1)
        self.assertEqual((self.root / "out" / "m.gguf").read_bytes(), b"gguf")

    def test_a_changed_script_is_refused_before_anything_runs(self) -> None:
        config = self.config()
        self.script.write_text("raise SystemExit(0)\n", encoding="utf-8")
        with self.assertRaises(gguf.GgufError):
            gguf.run_export(config, self.script)
        self.assertFalse((self.root / "out").exists())

    def test_a_missing_model_directory_is_refused(self) -> None:
        self.model.rmdir()
        with self.assertRaisesRegex(gguf.GgufError, "is not a directory"):
            gguf.run_export(self.config(), self.script)

    def test_a_failing_step_is_reported(self) -> None:
        failing = self.root / "fail.py"
        failing.write_text("raise SystemExit(3)\n", encoding="utf-8")
        config = self.config(converter={"blob": gguf.blob_id(failing.read_bytes())})
        with self.assertRaisesRegex(gguf.GgufError, "exited with 3"):
            gguf.run_export(config, failing)


class Command(unittest.TestCase):
    def test_the_dry_run_prints_the_argv_lists_as_json(self) -> None:
        code, out, err = invoke("lm", "gguf", "--config", str(FIXTURE), "--dry-run")
        self.assertEqual((code, err), (0, ""))
        lines = out.splitlines()
        convert = json.loads(next(line for line in lines if line.startswith('["python3"')))
        self.assertEqual(convert[1], "convert_hf_to_gguf.py")
        quantize = json.loads(next(line for line in lines if line.startswith('["llama-quantize"')))
        self.assertEqual(quantize[-1], "Q4_K_M")
        self.assertIn("dry run: nothing was executed", out)
        self.assertIn("must be verified again when it is used", out)
        self.assertIn("not checked", out)

    def test_a_matching_converter_copy_is_confirmed(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            script = Path(directory) / "convert.py"
            script.write_text("pass\n", encoding="utf-8")
            text = FIXTURE.read_text(encoding="utf-8").replace(
                BLOB, gguf.blob_id(script.read_bytes())
            )
            config = Path(directory) / "gguf.toml"
            config.write_text(text, encoding="utf-8")
            code, out, _ = invoke(
                "lm", "gguf", "--config", str(config), "--dry-run", "--converter-path", str(script)
            )
            self.assertEqual(code, 0)
            self.assertIn("matches the pinned blob id", out)
            script.write_text("pass  \n", encoding="utf-8")
            code, out, err = invoke(
                "lm", "gguf", "--config", str(config), "--dry-run", "--converter-path", str(script)
            )
            self.assertEqual((code, out), (2, ""))
            self.assertIn("has the git blob id", err)

    def test_a_branch_reference_exits_with_two(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            config = Path(directory) / "gguf.toml"
            config.write_text(
                FIXTURE.read_text(encoding="utf-8").replace(PIN, "master"), encoding="utf-8"
            )
            code, out, err = invoke("lm", "gguf", "--config", str(config), "--dry-run")
        self.assertEqual((code, out), (2, ""))
        self.assertIn("40-character lowercase commit id", err)

    def test_an_export_needs_a_local_converter(self) -> None:
        code, _, err = invoke("lm", "gguf", "--config", str(FIXTURE))
        self.assertEqual(code, 2)
        self.assertIn("--converter-path", err)


if __name__ == "__main__":
    unittest.main()
