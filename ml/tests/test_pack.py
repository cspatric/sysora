import io
import tempfile
import tomllib
import unittest
from contextlib import redirect_stdout
from pathlib import Path

from sysora_ml import (
    InputSpec,
    Layer,
    ManifestError,
    Network,
    PackBuilder,
    Thresholds,
    loads,
    verify,
)
from sysora_ml.cli import main
from sysora_ml.pack import feature


def network(inputs: int = 2, outputs: int = 1) -> Network:
    weight = tuple(tuple(0.25 for _ in range(inputs)) for _ in range(outputs))
    return Network((Layer(weight, tuple(0.0 for _ in range(outputs)), "sigmoid"),))


def builder() -> PackBuilder:
    pack = PackBuilder("test", "0.0.1")
    pack.add(
        id="nano-memory",
        tier="nano",
        domain="memory",
        network=network(),
        input=InputSpec(window=2, features=(feature("mem.used_percent", 50.0, 10.0),)),
        thresholds=Thresholds(0.7, 0.9),
        license="Apache-2.0",
    )
    return pack


class PackTests(unittest.TestCase):
    def test_a_written_pack_verifies_and_matches_its_manifest(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            builder().write(root)
            self.assertEqual(verify(root), [])
            document = tomllib.loads((root / "manifest.toml").read_text())
            self.assertEqual(document["model"][0]["file"], "nano-memory.safetensors")
            tensors = loads((root / "nano-memory.safetensors").read_bytes())
            self.assertEqual(sorted(tensors), ["layers.0.bias", "layers.0.weight"])

    def test_tampering_is_detected(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            builder().write(root)
            weights = root / "nano-memory.safetensors"
            blob = bytearray(weights.read_bytes())
            blob[-1] ^= 0xFF
            weights.write_bytes(bytes(blob))
            problems = verify(root)
            self.assertEqual([problem.model for problem in problems], ["nano-memory"])
            self.assertIn("digest", problems[0].message)

    def test_a_missing_weight_file_or_manifest_is_reported(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            self.assertEqual(len(verify(root)), 1)
            builder().write(root)
            (root / "nano-memory.safetensors").unlink()
            self.assertIn("cannot read", verify(root)[0].message)

    def test_the_network_must_match_the_declared_input(self) -> None:
        pack = PackBuilder("test", "0.0.1")
        with self.assertRaises(ManifestError):
            pack.add(
                id="wrong",
                tier="nano",
                domain="memory",
                network=network(inputs=3),
                input=InputSpec(window=2, features=(feature("a.b", 0.0, 1.0),)),
                thresholds=Thresholds(0.5, 0.9),
                license="Apache-2.0",
            )

    def test_a_model_must_produce_one_score(self) -> None:
        pack = PackBuilder("test", "0.0.1")
        with self.assertRaises(ManifestError):
            pack.add(
                id="wide",
                tier="nano",
                domain="memory",
                network=network(outputs=2),
                input=InputSpec(window=2, features=(feature("a.b", 0.0, 1.0),)),
                thresholds=Thresholds(0.5, 0.9),
                license="Apache-2.0",
            )

    def test_the_command_line_writes_and_verifies_the_fixture(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "pack"
            written = io.StringIO()
            with redirect_stdout(written):
                self.assertEqual(main(["fixture", "--out", str(root)]), 0)
            self.assertIn(str(root), written.getvalue())
            verified = io.StringIO()
            with redirect_stdout(verified):
                self.assertEqual(main(["verify", str(root)]), 0)
            self.assertEqual(verified.getvalue(), "every model verified\n")
            (root / "nano-contract.safetensors").write_bytes(b"tampered")
            rejected = io.StringIO()
            with redirect_stdout(rejected):
                self.assertEqual(main(["verify", str(root)]), 1)
            self.assertIn("rejected nano-contract", rejected.getvalue())


if __name__ == "__main__":
    unittest.main()
