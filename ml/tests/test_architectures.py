import json
import math
import tempfile
import unittest
from pathlib import Path

import numpy as np

from closeness import difference
from sysora_ml.architectures import (
    autoencoder_error,
    build,
    dense,
    gru,
    render_expected,
    tcn,
    write,
)
from sysora_ml.safetensors_io import SafetensorsError, Tensor, dumps

FIXTURES = Path(__file__).parent / "fixtures" / "architectures"


def array(*values: float) -> np.ndarray:
    return np.array(values, dtype=np.float64)


class ClosedFormTests(unittest.TestCase):
    def test_a_dense_stack_applies_each_activation(self) -> None:
        weights = {
            "layers.0.weight": np.array([[1.0, -1.0]]),
            "layers.0.bias": array(0.5),
            "layers.1.weight": np.array([[2.0]]),
            "layers.1.bias": array(0.0),
        }
        result = dense(weights, ["relu", "identity"], array(3.0, 1.0))
        self.assertEqual(result.tolist(), [5.0])
        self.assertEqual(dense(weights, ["relu", "identity"], array(0.0, 4.0)).tolist(), [0.0])

    def test_a_gru_step_matches_the_gate_equations(self) -> None:
        weights = {
            "gru.weight_ih": np.zeros((3, 1)),
            "gru.weight_hh": np.zeros((3, 1)),
            "gru.bias_ih": array(0.0, 0.0, 1.0),
            "gru.bias_hh": array(0.0, 0.0, 0.0),
            "layers.0.weight": np.array([[1.0]]),
            "layers.0.bias": array(0.0),
        }
        result = gru(weights, ["identity"], array(7.0), 1)
        self.assertAlmostEqual(result[0], 0.5 * math.tanh(1.0))

    def test_a_gru_reads_channels_as_rows_of_the_flat_input(self) -> None:
        weights = {
            "gru.weight_ih": np.array([[0.0, 0.0], [0.0, 0.0], [1.0, 0.0]]),
            "gru.weight_hh": np.zeros((3, 1)),
            "gru.bias_ih": np.zeros(3),
            "gru.bias_hh": np.zeros(3),
            "layers.0.weight": np.array([[1.0]]),
            "layers.0.bias": array(0.0),
        }
        first_channel = gru(weights, ["identity"], array(2.0, 9.0, 100.0, 100.0), 2)
        second_channel = gru(weights, ["identity"], array(100.0, 100.0, 2.0, 9.0), 2)
        self.assertNotAlmostEqual(first_channel[0], second_channel[0])

    def test_a_tcn_is_causal_and_zero_padded(self) -> None:
        weights = {
            "tcn.0.weight": np.array([[[1.0, 2.0]]]),
            "tcn.0.bias": array(0.0),
            "layers.0.weight": np.array([[1.0]]),
            "layers.0.bias": array(0.0),
        }
        self.assertEqual(tcn(weights, ["identity"], array(1.0, 2.0, 3.0), 1).tolist(), [8.0])
        self.assertEqual(tcn(weights, ["identity"], array(5.0, 2.0, 3.0), 1).tolist(), [8.0])
        self.assertEqual(tcn(weights, ["identity"], array(1.0, 2.0, 9.0), 1).tolist(), [20.0])

    def test_a_second_tcn_layer_doubles_the_dilation(self) -> None:
        weights = {
            "tcn.0.weight": np.array([[[0.0, 1.0]]]),
            "tcn.0.bias": array(0.0),
            "tcn.1.weight": np.array([[[1.0, 0.0]]]),
            "tcn.1.bias": array(0.0),
            "layers.0.weight": np.array([[1.0]]),
            "layers.0.bias": array(0.0),
        }
        result = tcn(weights, ["identity"], array(1.0, 2.0, 3.0, 4.0), 1)
        self.assertEqual(result.tolist(), [2.0])

    def test_the_autoencoder_error_is_the_mean_squared_difference(self) -> None:
        weights = {"layers.0.weight": np.zeros((2, 2)), "layers.0.bias": array(1.0, 1.0)}
        self.assertEqual(autoencoder_error(weights, ["identity"], array(2.0, 4.0)), 5.0)


class FixtureTests(unittest.TestCase):
    def test_the_committed_files_are_what_the_generator_writes(self) -> None:
        files, expected = build()
        for name, blob in files.items():
            self.assertEqual((FIXTURES / name).read_bytes(), blob, name)
        committed = json.loads((FIXTURES / "expected.json").read_text(encoding="utf-8"))
        self.assertIsNone(difference(committed, json.loads(render_expected(expected))))

    def test_writing_twice_gives_identical_files(self) -> None:
        with tempfile.TemporaryDirectory() as first, tempfile.TemporaryDirectory() as second:
            write(Path(first))
            write(Path(second))
            for path in Path(first).iterdir():
                self.assertEqual(path.read_bytes(), (Path(second) / path.name).read_bytes())

    def test_every_model_has_distinct_outputs_across_cases(self) -> None:
        document = json.loads((FIXTURES / "expected.json").read_text(encoding="utf-8"))
        for name, model in document["models"].items():
            outputs = {tuple(case["output"]) for case in model["cases"]}
            self.assertGreater(len(outputs), 3, name)

    def test_half_precision_files_round_trip_through_the_writer(self) -> None:
        blob = dumps({"a": Tensor((2,), (0.5, -1.25))}, "F16")
        header_length = int.from_bytes(blob[:8], "little")
        header = json.loads(blob[8 : 8 + header_length])
        self.assertEqual(header["a"]["dtype"], "F16")
        self.assertEqual(len(blob) - 8 - header_length, 4)
        with self.assertRaises(SafetensorsError):
            dumps({"a": Tensor((1,), (1.0,))}, "I8")


if __name__ == "__main__":
    unittest.main()
