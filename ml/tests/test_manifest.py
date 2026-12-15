import tomllib
import unittest
from dataclasses import replace
from typing import Any

from sysora_ml import Feature, InputSpec, Manifest, ManifestError, ModelEntry, Thresholds

DIGEST = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"


BASE = ModelEntry(
    id="nano-memory",
    tier="nano",
    domain="memory",
    file="nano-memory.safetensors",
    sha256=DIGEST,
    activations=("relu", "sigmoid"),
    license="Apache-2.0",
    input=InputSpec(
        window=4,
        features=(
            Feature("mem.used_percent", 50.0, 20.0),
            Feature("pressure.some_avg10", 1.0, 3.0, {"resource": "memory"}),
        ),
    ),
    thresholds=Thresholds(0.7, 0.9),
    source="https://example.invalid/demo",
)


def entry(**changes: Any) -> ModelEntry:
    return replace(BASE, **changes)


class ManifestTests(unittest.TestCase):
    def test_the_rendered_manifest_is_valid_toml_with_the_expected_structure(self) -> None:
        text = Manifest("demo", "0.1.0", (entry(),)).render()
        document = tomllib.loads(text)
        self.assertEqual(document["schema"], 1)
        model = document["model"][0]
        self.assertEqual(model["id"], "nano-memory")
        self.assertEqual(model["activations"], ["relu", "sigmoid"])
        self.assertEqual(model["thresholds"], {"warning": 0.7, "critical": 0.9})
        self.assertEqual(model["input"]["window"], 4)
        features = model["input"]["features"]
        self.assertEqual(features[0], {"series": "mem.used_percent", "mean": 50.0, "std": 20.0})
        self.assertEqual(features[1]["labels"], {"resource": "memory"})

    def test_the_interval_is_written_only_when_the_input_has_one(self) -> None:
        without = tomllib.loads(Manifest("demo", "0.1.0", (entry(),)).render())
        self.assertNotIn("interval_ms", without["model"][0]["input"])
        paced = replace(BASE.input, interval_ms=10_000)
        with_interval = tomllib.loads(Manifest("demo", "0.1.0", (entry(input=paced),)).render())
        self.assertEqual(with_interval["model"][0]["input"]["interval_ms"], 10_000)

    def test_strings_are_escaped(self) -> None:
        text = Manifest('quote"d', "1\\0", (entry(),)).render()
        document = tomllib.loads(text)
        self.assertEqual(document["name"], 'quote"d')
        self.assertEqual(document["version"], "1\\0")

    def test_invalid_entries_are_rejected(self) -> None:
        cases = {
            "empty id": entry(id=" "),
            "unknown tier": entry(tier="giant"),
            "path in file": entry(file="../x.safetensors"),
            "short digest": entry(sha256="abc"),
            "unknown activation": entry(activations=("relu", "swish")),
            "inverted thresholds": entry(thresholds=Thresholds(0.9, 0.6)),
            "zero threshold": entry(thresholds=Thresholds(0.0, 0.5)),
            "threshold above one": entry(thresholds=Thresholds(0.5, 1.5)),
            "empty window": entry(input=InputSpec(0, (Feature("a", 0.0, 1.0),))),
            "no features": entry(input=InputSpec(4, ())),
            "zero std": entry(input=InputSpec(4, (Feature("a", 0.0, 0.0),))),
            "blank series": entry(input=InputSpec(4, (Feature(" ", 0.0, 1.0),))),
            "zero interval": entry(input=InputSpec(4, (Feature("a", 0.0, 1.0),), 0)),
            "negative interval": entry(input=InputSpec(4, (Feature("a", 0.0, 1.0),), -5)),
        }
        for label, invalid in cases.items():
            with self.subTest(label), self.assertRaises(ManifestError):
                Manifest("demo", "0.1.0", (invalid,)).render()

    def test_duplicate_ids_are_rejected(self) -> None:
        with self.assertRaises(ManifestError):
            Manifest("demo", "0.1.0", (entry(), entry())).render()

    def test_normalization_matches_the_rust_definition(self) -> None:
        feature = Feature("mem.used_percent", 50.0, 10.0)
        self.assertAlmostEqual(feature.normalize(70.0), 2.0)
        self.assertEqual(feature.normalize(1e9), 10.0)
        self.assertEqual(feature.normalize(-1e9), -10.0)


if __name__ == "__main__":
    unittest.main()
