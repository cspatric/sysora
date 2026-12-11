import math
import unittest

from sysora_ml import Layer, Network, NetworkError


def tiny() -> Network:
    hidden = Layer(((1.0, 0.0), (0.0, 1.0), (1.0, 1.0)), (0.0, 0.0, -1.0), "relu")
    output = Layer(((0.5, 0.5, 1.0),), (0.25,), "identity")
    return Network((hidden, output))


class NetworkTests(unittest.TestCase):
    def test_prediction_matches_the_documented_example(self) -> None:
        self.assertAlmostEqual(tiny().predict([2.0, 4.0])[0], 8.25)

    def test_activations_behave(self) -> None:
        def run(name: str, value: float) -> float:
            return Network((Layer(((1.0,),), (0.0,), name),)).predict([value])[0]

        self.assertEqual(run("identity", -3.5), -3.5)
        self.assertEqual(run("relu", -2.0), 0.0)
        self.assertAlmostEqual(run("sigmoid", 0.0), 0.5)
        self.assertAlmostEqual(run("tanh", 0.7), math.tanh(0.7))
        self.assertEqual(run("sigmoid", -1000.0), 0.0)
        self.assertEqual(run("sigmoid", 1000.0), 1.0)

    def test_shapes_are_checked(self) -> None:
        with self.assertRaises(NetworkError):
            Layer(((1.0, 2.0), (3.0,)), (0.0, 0.0), "relu")
        with self.assertRaises(NetworkError):
            Layer(((1.0,),), (0.0, 1.0), "relu")
        with self.assertRaises(NetworkError):
            Layer(((1.0,),), (0.0,), "swish")
        with self.assertRaises(NetworkError):
            Network((Layer(((1.0, 1.0),), (0.0,), "relu"), Layer(((1.0, 1.0),), (0.0,), "relu")))
        with self.assertRaises(NetworkError):
            tiny().predict([1.0])

    def test_tensors_follow_the_torch_linear_layout(self) -> None:
        tensors = tiny().tensors()
        self.assertEqual(
            sorted(tensors),
            [
                "layers.0.bias",
                "layers.0.weight",
                "layers.1.bias",
                "layers.1.weight",
            ],
        )
        self.assertEqual(tensors["layers.0.weight"].shape, (3, 2))
        self.assertEqual(tensors["layers.1.weight"].shape, (1, 3))
        self.assertEqual(tensors["layers.0.weight"].values, (1.0, 0.0, 0.0, 1.0, 1.0, 1.0))

    def test_a_network_is_rebuilt_from_its_tensors(self) -> None:
        network = tiny()
        rebuilt = Network.from_tensors(network.tensors(), network.activations)
        self.assertEqual(rebuilt, network)


if __name__ == "__main__":
    unittest.main()
