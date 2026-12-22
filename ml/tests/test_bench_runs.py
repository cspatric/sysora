import json
import tempfile
import unittest
from pathlib import Path

from campaign import CONFIG_SHA, SHA, VERSION, manifest_text, write_run
from sysora_ml.bench.errors import BenchError, RefusalError
from sysora_ml.bench.inputs import InputError, read_overhead, read_support
from sysora_ml.bench.manifest import ManifestError, parse_manifest
from sysora_ml.bench.runs import RunDir, discover, ensure_comparable


def manifest(
    *,
    status: str = "complete",
    kind: str = "fault",
    reliable: bool = True,
) -> str:
    return manifest_text(
        "run-1",
        status=status,
        kind=kind,
        mechanism="memory_growth",
        reliable=reliable,
        version=VERSION,
        sha=SHA,
        config_sha=CONFIG_SHA,
        scenario="memory-growth",
        seed=1,
    )


class ManifestTests(unittest.TestCase):
    def test_every_field_of_the_contract_is_read(self) -> None:
        run = parse_manifest(manifest(), "fallback")
        self.assertEqual(run.name, "run-1")
        self.assertTrue(run.complete)
        self.assertFalse(run.unreliable)
        self.assertEqual(run.kind, "fault")
        self.assertEqual(run.faults, ("memory-growth",))
        self.assertEqual(run.mechanisms, ("memory_growth",))
        self.assertEqual(run.split, "train")
        self.assertEqual(run.seed, 1)
        self.assertEqual(run.agent.version, VERSION)
        self.assertEqual(run.agent.sha256, SHA)
        self.assertEqual(run.agent.config_sha256, CONFIG_SHA)
        self.assertEqual(run.agent.namespaces, ("user", "mount"))
        self.assertEqual(run.host.environment, "unit-host")
        self.assertEqual(run.host.cpus, 8)
        self.assertEqual(run.host.memory_mib, 16000)
        self.assertEqual(run.cost.duration_seconds, 240.0)
        self.assertEqual(run.cost.threads, 10.0)

    def test_the_name_falls_back_to_the_directory(self) -> None:
        text = manifest().replace('name = "run-1"\n', "")
        self.assertEqual(parse_manifest(text, "directory").name, "directory")

    def test_a_host_marked_unreliable_carries_its_reasons(self) -> None:
        run = parse_manifest(manifest(reliable=False), "x")
        self.assertTrue(run.unreliable)
        self.assertEqual(run.host.unreliable_reasons, ("the load average was above the limit",))

    def test_a_host_without_the_flag_is_not_called_unreliable(self) -> None:
        text = manifest().replace("reliable = true\n", "")
        run = parse_manifest(text, "x")
        self.assertIsNone(run.host.reliable)
        self.assertFalse(run.unreliable)

    def test_a_status_other_than_complete_is_not_complete(self) -> None:
        for status in ("interrupted", "failed"):
            self.assertFalse(parse_manifest(manifest(status=status), "x").complete)

    def test_a_run_without_a_cost_table_still_reads(self) -> None:
        text = manifest().split("[cost]")[0]
        run = parse_manifest(text, "x")
        self.assertIsNone(run.cost.cpu_seconds)

    def test_wrong_manifests_are_rejected_with_the_field(self) -> None:
        cases = {
            "schema": manifest().replace("schema = 1", "schema = 2"),
            "status": manifest(status="paused"),
            "kind": manifest(kind="surprise"),
            "agent.sha256": manifest().replace(f'sha256 = "{SHA}"\n', ""),
            "agent.version": manifest().replace(f'version = "{VERSION}"', "version = 3"),
            "host.cpus": manifest().replace("cpus = 8", 'cpus = "eight"'),
            "host.reliable": manifest().replace("reliable = true", 'reliable = "yes"'),
            "faults": manifest().replace('faults = ["memory-growth"]', "faults = [1]"),
            "cost.threads": manifest().replace("threads = 10", "threads = true"),
        }
        for field, text in cases.items():
            with self.subTest(field=field), self.assertRaises(ManifestError) as caught:
                parse_manifest(text, "x")
            self.assertIn(field.split(".")[-1], str(caught.exception))

    def test_text_that_is_not_toml_is_rejected(self) -> None:
        with self.assertRaises(ManifestError):
            parse_manifest("schema = ", "x")


class DiscoveryTests(unittest.TestCase):
    def setUp(self) -> None:
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)

    def test_runs_are_found_in_a_stable_order(self) -> None:
        for name in ("c", "a", "b"):
            write_run(self.root, name, seed=1)
        self.assertEqual([run.name for run in discover(self.root)], ["a", "b", "c"])

    def test_runs_nested_in_campaign_directories_are_found_by_relative_path(self) -> None:
        write_run(self.root / "first", "one", seed=1)
        write_run(self.root / "second", "one", seed=2)
        names = [run.name for run in discover(self.root)]
        self.assertEqual(names, ["first/one", "second/one"])

    def test_a_single_run_directory_is_a_valid_root(self) -> None:
        path = write_run(self.root, "alone", seed=1)
        runs = discover(path)
        self.assertEqual([run.name for run in runs], ["alone"])

    def test_the_files_of_a_run_are_resolved(self) -> None:
        path = write_run(self.root, "one", seed=1)
        run = discover(self.root)[0]
        self.assertEqual(run.trace, path / "trace.jsonl")
        self.assertEqual(run.timeline, path / "timeline.toml")
        self.assertEqual(run.alerts, path / "alerts.jsonl")
        self.assertEqual(run.config, path / "sysora.toml")

    def test_a_trace_without_run_toml_is_refused_by_name(self) -> None:
        write_run(self.root, "good", seed=1)
        write_run(self.root, "bare", seed=2, manifest=False)
        with self.assertRaises(RefusalError) as caught:
            discover(self.root)
        self.assertIn("bare", str(caught.exception))
        self.assertIn("run.toml", str(caught.exception))

    def test_an_invalid_manifest_is_refused_by_name(self) -> None:
        path = write_run(self.root, "broken", seed=1)
        (path / "run.toml").write_text('schema = 1\nstatus = "paused"\n', encoding="utf-8")
        with self.assertRaises(RefusalError) as caught:
            discover(self.root)
        self.assertIn("broken", str(caught.exception))

    def test_a_path_that_is_not_a_directory_is_refused(self) -> None:
        with self.assertRaises(RefusalError):
            discover(self.root / "missing")

    def test_an_empty_directory_has_no_runs(self) -> None:
        self.assertEqual(discover(self.root), [])

    def test_a_run_nested_too_deep_is_not_taken_for_a_run(self) -> None:
        write_run(self.root / "a" / "b" / "c", "deep", seed=1)
        self.assertEqual(discover(self.root), [])


class ComparabilityTests(unittest.TestCase):
    def setUp(self) -> None:
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)

    def runs(
        self, version: str = VERSION, sha: str = SHA, config_sha: str = CONFIG_SHA
    ) -> list[RunDir]:
        write_run(self.root, "run-1", seed=1)
        write_run(self.root, "run-2", seed=2)
        write_run(self.root, "run-3", seed=3, version=version, sha=sha, config_sha=config_sha)
        return discover(self.root)

    def test_runs_recorded_with_the_same_agent_and_configuration_pass(self) -> None:
        ensure_comparable(self.runs())

    def test_a_different_version_is_refused_and_both_groups_are_named(self) -> None:
        with self.assertRaises(RefusalError) as caught:
            ensure_comparable(self.runs(version="0.2.0"))
        message = str(caught.exception)
        self.assertIn("agent.version differs", message)
        self.assertIn("run-1, run-2", message)
        self.assertIn("run-3", message)
        self.assertNotIn("agent.sha256", message)
        self.assertNotIn("agent.config_sha256", message)

    def test_a_different_binary_is_refused(self) -> None:
        with self.assertRaises(RefusalError) as caught:
            ensure_comparable(self.runs(sha="c" * 64))
        message = str(caught.exception)
        self.assertIn("agent.sha256 differs", message)
        self.assertIn("run-3", message)
        self.assertNotIn("agent.version", message)

    def test_a_different_configuration_is_refused(self) -> None:
        with self.assertRaises(RefusalError) as caught:
            ensure_comparable(self.runs(config_sha="d" * 64))
        message = str(caught.exception)
        self.assertIn("agent.config_sha256 differs", message)
        self.assertIn("run-3", message)
        self.assertNotIn("agent.sha256", message)

    def test_every_differing_field_is_named_at_once(self) -> None:
        with self.assertRaises(RefusalError) as caught:
            ensure_comparable(self.runs(version="9", sha="e" * 64, config_sha="f" * 64))
        message = str(caught.exception)
        for field in ("agent.version", "agent.sha256", "agent.config_sha256"):
            self.assertIn(field, message)

    def test_a_refusal_is_a_bench_error(self) -> None:
        with self.assertRaises(BenchError):
            ensure_comparable(self.runs(version="0.2.0"))


class InputTests(unittest.TestCase):
    def setUp(self) -> None:
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)

    def write(self, name: str, document: object) -> Path:
        path = self.root / name
        path.write_text(json.dumps(document), encoding="utf-8")
        return path

    def test_a_support_file_is_read_in_a_stable_order(self) -> None:
        path = self.write(
            "support.json",
            {
                "schema": 1,
                "environment": "unit",
                "faults": [
                    {"id": "b", "mechanism": "m", "supported": False, "reason": "no controller"},
                    {"id": "a", "mechanism": None, "supported": True, "reason": None},
                ],
            },
        )
        support = read_support(path)
        self.assertEqual(support.environment, "unit")
        self.assertEqual([item.id for item in support.faults], ["a", "b"])
        self.assertFalse(support.faults[1].supported)
        self.assertEqual(support.faults[1].reason, "no controller")

    def test_a_support_file_of_another_schema_is_rejected(self) -> None:
        path = self.write("support.json", {"schema": 2, "faults": []})
        with self.assertRaises(InputError) as caught:
            read_support(path)
        self.assertIn("schema", str(caught.exception))

    def test_malformed_support_files_are_rejected(self) -> None:
        cases = [
            {"schema": 1},
            {"schema": 1, "faults": [{"id": "a"}]},
            {"schema": 1, "faults": [{"id": "a", "supported": "yes"}]},
            {"schema": 1, "faults": [{"id": "a", "supported": True, "reason": 3}]},
            {"schema": 1, "faults": [{"id": "a", "supported": True, "mechanism": 3}]},
            [],
        ]
        for index, document in enumerate(cases):
            with self.subTest(index=index), self.assertRaises(InputError):
                read_support(self.write(f"support-{index}.json", document))

    def test_text_that_is_not_json_is_rejected(self) -> None:
        path = self.root / "support.json"
        path.write_text("{", encoding="utf-8")
        with self.assertRaises(InputError):
            read_support(path)

    def test_an_overhead_file_is_read(self) -> None:
        document = {
            "schema": 1,
            "agent": {"version": "1.2.3", "sha256": "ab" * 32},
            "scenarios": [{"name": "idle", "summary": {}}],
        }
        overhead = read_overhead(self.write("overhead.json", document))
        self.assertEqual(overhead.agent_version, "1.2.3")
        self.assertEqual(overhead.agent_sha256, "ab" * 32)
        self.assertEqual(overhead.document["scenarios"][0]["name"], "idle")

    def test_an_overhead_file_without_an_agent_still_reads(self) -> None:
        overhead = read_overhead(self.write("o.json", {"schema": 1, "scenarios": []}))
        self.assertIsNone(overhead.agent_version)
        self.assertIsNone(overhead.agent_sha256)

    def test_malformed_overhead_files_are_rejected(self) -> None:
        cases = [
            {"schema": 3, "scenarios": []},
            {"schema": 1},
            {"schema": 1, "scenarios": [{"summary": {}}]},
            {"schema": 1, "scenarios": ["idle"]},
        ]
        for index, document in enumerate(cases):
            with self.subTest(index=index), self.assertRaises(InputError):
                read_overhead(self.write(f"overhead-{index}.json", document))


if __name__ == "__main__":
    unittest.main()
