import tomllib
import unittest
from pathlib import Path
from typing import Any

from sysora_ml.evaluation.detectors import IMPLEMENTED, implemented_ids

DEFINITION = Path(__file__).resolve().parents[2] / "bench" / "benchmark.toml"


def unknown_implemented(document: dict[str, Any]) -> list[str]:
    known = implemented_ids()
    return [
        str(entry.get("id"))
        for entry in document.get("baseline", [])
        if entry.get("status") == IMPLEMENTED and str(entry.get("id", "")).lower() not in known
    ]


class DeclaredBaselinesTests(unittest.TestCase):
    def test_a_baseline_declared_implemented_but_missing_from_the_registry_is_found(self) -> None:
        document = tomllib.loads(
            '[[baseline]]\nid = "b1"\nstatus = "implemented"\n\n'
            '[[baseline]]\nid = "b9"\nstatus = "implemented"\n\n'
            '[[baseline]]\nid = "b4"\nstatus = "interface-only"\n'
        )
        self.assertEqual(unknown_implemented(document), ["b9"])

    def test_the_case_of_an_identifier_does_not_matter(self) -> None:
        document = tomllib.loads('[[baseline]]\nid = "B2"\nstatus = "implemented"\n')
        self.assertEqual(unknown_implemented(document), [])

    def test_a_baseline_that_is_not_implemented_is_not_required_to_exist(self) -> None:
        document = tomllib.loads('[[baseline]]\nid = "b5"\nstatus = "not-implemented"\n')
        self.assertEqual(unknown_implemented(document), [])

    def test_a_definition_without_baselines_finds_nothing(self) -> None:
        self.assertEqual(unknown_implemented({}), [])


class CommittedDefinitionTests(unittest.TestCase):
    def setUp(self) -> None:
        if not DEFINITION.is_file():
            self.skipTest("bench/benchmark.toml is not in this checkout")
        self.document = tomllib.loads(DEFINITION.read_text(encoding="utf-8"))

    def test_the_definition_declares_baselines(self) -> None:
        entries = self.document.get("baseline", [])
        self.assertTrue(entries)
        for entry in entries:
            self.assertIsInstance(entry.get("id"), str)
            self.assertIsInstance(entry.get("status"), str)

    def test_every_baseline_declared_implemented_exists_in_the_registry(self) -> None:
        self.assertEqual(unknown_implemented(self.document), [])

    def test_the_identifiers_are_unique(self) -> None:
        identifiers = [str(entry["id"]).lower() for entry in self.document.get("baseline", [])]
        self.assertEqual(len(identifiers), len(set(identifiers)))


if __name__ == "__main__":
    unittest.main()
