import tempfile
import tomllib
import unittest
from pathlib import Path

from sysora_ml import fixture, loads
from sysora_ml.network import ACTIVATIONS

COMMITTED = Path(__file__).parent / "fixtures" / "pack"


class ContractTests(unittest.TestCase):
    def test_the_committed_fixture_is_exactly_what_the_tooling_writes(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            fresh = Path(directory)
            fixture.write(fresh)
            names = sorted(path.name for path in fresh.iterdir())
            self.assertEqual(names, sorted(path.name for path in COMMITTED.iterdir()))
            for name in names:
                with self.subTest(name):
                    self.assertEqual((fresh / name).read_bytes(), (COMMITTED / name).read_bytes())

    def test_the_fixture_exercises_every_activation(self) -> None:
        self.assertEqual(set(fixture.network().activations), set(ACTIVATIONS))

    def test_the_weights_follow_the_documented_tensor_layout(self) -> None:
        tensors = loads((COMMITTED / "nano-contract.safetensors").read_bytes())
        expected = sorted(
            f"layers.{index}.{kind}"
            for index in range(len(fixture.LAYERS))
            for kind in ("weight", "bias")
        )
        self.assertEqual(sorted(tensors), expected)
        for index, (outputs, inputs, _) in enumerate(fixture.LAYERS):
            self.assertEqual(tensors[f"layers.{index}.weight"].shape, (outputs, inputs))
            self.assertEqual(tensors[f"layers.{index}.bias"].shape, (outputs,))

    def test_the_expectations_cover_the_fixture_inputs(self) -> None:
        document = tomllib.loads((COMMITTED / "expected.toml").read_text())
        self.assertEqual(len(document["case"]), len(fixture.CASES))
        self.assertEqual(len(document["normalization"]), len(fixture.NORMALIZATION))
        for case in document["case"]:
            self.assertEqual(len(case["input"]), fixture.spec().input_len)
            self.assertTrue(0.0 < case["output"] < 1.0)


if __name__ == "__main__":
    unittest.main()
