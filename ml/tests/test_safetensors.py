import json
import struct
import unittest

from sysora_ml import SafetensorsError, Tensor, dumps, loads


class SafetensorsTests(unittest.TestCase):
    def test_a_tensor_checks_that_values_match_its_shape(self) -> None:
        with self.assertRaises(SafetensorsError):
            Tensor((2, 2), (1.0, 2.0, 3.0))
        with self.assertRaises(SafetensorsError):
            Tensor((0, 2), ())

    def test_values_outside_f32_are_rejected(self) -> None:
        with self.assertRaises(SafetensorsError):
            Tensor((1,), (1e60,)).to_bytes()

    def test_the_layout_follows_the_safetensors_specification(self) -> None:
        blob = dumps({"b": Tensor((1,), (2.0,)), "a": Tensor((2,), (0.5, -1.0))})
        (length,) = struct.unpack_from("<Q", blob)
        self.assertEqual(length % 8, 0)
        header = json.loads(blob[8 : 8 + length])
        self.assertEqual(
            header,
            {
                "a": {"dtype": "F32", "shape": [2], "data_offsets": [0, 8]},
                "b": {"dtype": "F32", "shape": [1], "data_offsets": [8, 12]},
            },
        )
        self.assertEqual(blob[8 + length :], struct.pack("<3f", 0.5, -1.0, 2.0))

    def test_tensors_survive_a_round_trip(self) -> None:
        tensors = {
            "layers.0.weight": Tensor((2, 3), (0.25, -0.5, 1.0, 2.0, 4.0, -8.0)),
            "layers.0.bias": Tensor((2,), (0.125, -0.125)),
        }
        self.assertEqual(loads(dumps(tensors)), tensors)

    def test_serialization_is_deterministic(self) -> None:
        tensors = {"x": Tensor((1,), (1.5,)), "y": Tensor((1,), (2.5,))}
        self.assertEqual(dumps(tensors), dumps(dict(reversed(list(tensors.items())))))

    def test_truncated_files_are_rejected(self) -> None:
        blob = dumps({"x": Tensor((1,), (1.0,))})
        with self.assertRaises(SafetensorsError):
            loads(blob[:4])
        with self.assertRaises(SafetensorsError):
            loads(blob[:10])

    def test_other_dtypes_are_rejected(self) -> None:
        header = json.dumps({"x": {"dtype": "F16", "shape": [1], "data_offsets": [0, 2]}}).encode()
        header += b" " * (-len(header) % 8)
        blob = struct.pack("<Q", len(header)) + header + b"\x00\x00"
        with self.assertRaises(SafetensorsError):
            loads(blob)


if __name__ == "__main__":
    unittest.main()
