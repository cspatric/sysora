import unittest

import numpy as np

from sysora_ml.training.mlp import (
    Adam,
    Matrix,
    Mlp,
    MlpConfig,
    MlpError,
    balanced_weights,
    fit,
    sigmoid,
)


def problem(seed: int, rows: int = 12, inputs: int = 3) -> tuple[Matrix, Matrix, Matrix]:
    generator = np.random.default_rng(seed)
    features = generator.normal(size=(rows, inputs))
    labels = np.array([1.0 if index % 3 == 0 else 0.0 for index in range(rows)])
    weights = generator.uniform(0.5, 2.0, size=rows)
    return features, labels, weights


def numeric(model: Mlp, parameter: Matrix, arguments: tuple[Matrix, Matrix, Matrix]) -> Matrix:
    result = np.zeros_like(parameter)
    epsilon = 1e-6
    for index in np.ndindex(*parameter.shape):
        original = parameter[index]
        parameter[index] = original + epsilon
        plus = model.loss_and_gradients(*arguments)[0]
        parameter[index] = original - epsilon
        minus = model.loss_and_gradients(*arguments)[0]
        parameter[index] = original
        result[index] = (plus - minus) / (2.0 * epsilon)
    return result


class GradientTests(unittest.TestCase):
    def check(self, activation: str, hidden: tuple[int, ...]) -> None:
        config = MlpConfig(hidden=hidden, activation=activation, weight_decay=0.05, seed=3)
        model = Mlp(3, config)
        arguments = problem(seed=7)
        _, weight_gradients, bias_gradients = model.loss_and_gradients(*arguments)
        for parameter, analytic in zip(
            [*model.weights, *model.biases], [*weight_gradients, *bias_gradients], strict=True
        ):
            expected = numeric(model, parameter, arguments)
            np.testing.assert_allclose(analytic, expected, rtol=1e-5, atol=1e-8)

    def test_relu_gradients_match_finite_differences(self) -> None:
        self.check("relu", (5, 4))

    def test_tanh_gradients_match_finite_differences(self) -> None:
        self.check("tanh", (6,))

    def test_a_network_without_a_hidden_layer_is_logistic_regression(self) -> None:
        self.check("relu", ())


class InitializationTests(unittest.TestCase):
    def test_the_same_seed_gives_the_same_weights(self) -> None:
        first = Mlp(4, MlpConfig(seed=5))
        second = Mlp(4, MlpConfig(seed=5))
        other = Mlp(4, MlpConfig(seed=6))
        for left, right in zip(first.weights, second.weights, strict=True):
            np.testing.assert_array_equal(left, right)
        self.assertFalse(np.array_equal(first.weights[0], other.weights[0]))

    def test_shapes_follow_the_safetensors_layout(self) -> None:
        model = Mlp(6, MlpConfig(hidden=(5, 3)))
        self.assertEqual([weight.shape for weight in model.weights], [(5, 6), (3, 5), (1, 3)])
        self.assertEqual([bias.shape for bias in model.biases], [(5,), (3,), (1,)])
        self.assertEqual(model.inputs, 6)

    def test_biases_start_at_zero(self) -> None:
        model = Mlp(4, MlpConfig(hidden=(3,)))
        for bias in model.biases:
            self.assertFalse(bias.any())

    def test_bad_configurations_are_refused(self) -> None:
        for config in (
            MlpConfig(activation="gelu"),
            MlpConfig(hidden=(0,)),
            MlpConfig(learning_rate=0.0),
            MlpConfig(weight_decay=-1.0),
            MlpConfig(batch_size=0),
            MlpConfig(max_epochs=0),
            MlpConfig(patience=0),
        ):
            with self.subTest(config=config), self.assertRaises(MlpError):
                Mlp(2, config)
        with self.assertRaises(MlpError):
            Mlp(0, MlpConfig())

    def test_the_input_width_is_checked(self) -> None:
        model = Mlp(3, MlpConfig())
        with self.assertRaisesRegex(MlpError, "expected rows of 3"):
            model.predict(np.zeros((2, 4)))
        with self.assertRaises(MlpError):
            model.predict(np.zeros(3))


class SigmoidTests(unittest.TestCase):
    def test_it_is_stable_for_large_values(self) -> None:
        with np.errstate(over="raise", invalid="raise", divide="raise"):
            values = sigmoid(np.array([-1000.0, -1.0, 0.0, 1.0, 1000.0]))
        self.assertEqual(values[0], 0.0)
        self.assertEqual(values[2], 0.5)
        self.assertEqual(values[4], 1.0)
        self.assertAlmostEqual(float(values[1] + values[3]), 1.0)


class WeightTests(unittest.TestCase):
    def test_both_classes_carry_the_same_total_weight(self) -> None:
        labels = np.array([1.0, 0.0, 0.0, 0.0])
        weights = balanced_weights(labels)
        self.assertAlmostEqual(float(weights.mean()), 1.0)
        self.assertAlmostEqual(
            float(weights[labels == 1.0].sum()), float(weights[labels == 0.0].sum())
        )
        self.assertGreater(weights[0], weights[1])

    def test_one_class_cannot_be_weighted(self) -> None:
        with self.assertRaises(MlpError):
            balanced_weights(np.ones(3))
        with self.assertRaises(MlpError):
            balanced_weights(np.zeros(3))


def separable(seed: int, rows: int) -> tuple[Matrix, Matrix]:
    generator = np.random.default_rng(seed)
    features = generator.normal(size=(rows, 2))
    labels = (features[:, 0] + 0.5 * features[:, 1] > 0.2).astype(np.float64)
    return features, labels


class FitTests(unittest.TestCase):
    def accuracy(self, model: Mlp, features: Matrix, labels: Matrix) -> float:
        predicted = (model.predict(features) >= 0.5).astype(np.float64)
        return float((predicted == labels).mean())

    def test_it_learns_a_linearly_separable_problem(self) -> None:
        train_x, train_y = separable(1, 400)
        valid_x, valid_y = separable(2, 200)
        model = Mlp(2, MlpConfig(hidden=(8,), learning_rate=0.01, max_epochs=200, seed=1))
        outcome = fit(model, train_x, train_y, valid_x, valid_y)
        self.assertGreater(self.accuracy(model, valid_x, valid_y), 0.95)
        self.assertGreaterEqual(outcome.best_epoch, 1)
        self.assertLess(outcome.epochs[-1].train_loss, outcome.epochs[0].train_loss)

    def test_it_learns_a_problem_that_no_line_solves(self) -> None:
        generator = np.random.default_rng(4)
        features = generator.uniform(-1.0, 1.0, size=(800, 2))
        labels = ((features[:, 0] * features[:, 1]) > 0.0).astype(np.float64)
        model = Mlp(
            2,
            MlpConfig(hidden=(16,), activation="tanh", learning_rate=0.02, max_epochs=300, seed=2),
        )
        fit(model, features[:600], labels[:600], features[600:], labels[600:])
        self.assertGreater(self.accuracy(model, features[600:], labels[600:]), 0.9)

    def test_the_same_seed_gives_the_same_network(self) -> None:
        train_x, train_y = separable(1, 200)
        valid_x, valid_y = separable(2, 100)

        def trained() -> Mlp:
            model = Mlp(2, MlpConfig(hidden=(4,), max_epochs=15, seed=9))
            fit(model, train_x, train_y, valid_x, valid_y)
            return model

        first = trained()
        second = trained()
        for left, right in zip(first.weights, second.weights, strict=True):
            np.testing.assert_array_equal(left, right)

    def test_training_stops_when_the_validation_loss_stops_improving(self) -> None:
        train_x, train_y = separable(1, 200)
        valid_x, valid_y = separable(2, 100)
        model = Mlp(2, MlpConfig(hidden=(32,), learning_rate=0.05, patience=3, max_epochs=500))
        outcome = fit(model, train_x, train_y, valid_x, valid_y)
        self.assertTrue(outcome.stopped_early)
        self.assertLess(len(outcome.epochs), 500)
        self.assertEqual(len(outcome.epochs) - outcome.best_epoch, 3)

    def test_the_network_that_is_kept_is_the_best_one(self) -> None:
        train_x, train_y = separable(1, 200)
        valid_x, valid_y = separable(2, 100)
        model = Mlp(2, MlpConfig(hidden=(32,), learning_rate=0.05, patience=3, max_epochs=500))
        outcome = fit(model, train_x, train_y, valid_x, valid_y)
        best = min(epoch.validation_loss for epoch in outcome.epochs)
        kept = model.mean_loss(valid_x, valid_y, balanced_weights(valid_y))
        self.assertAlmostEqual(kept, best, places=9)

    def test_a_snapshot_can_be_restored(self) -> None:
        model = Mlp(2, MlpConfig(hidden=(3,)))
        snapshot = model.snapshot()
        before = model.weights[0].copy()
        model.weights[0] += 1.0
        model.restore(snapshot)
        np.testing.assert_array_equal(model.weights[0], before)

    def test_adam_moves_against_the_gradient(self) -> None:
        model = Mlp(2, MlpConfig(hidden=(2,), learning_rate=0.1))
        before = [parameter.copy() for parameter in [*model.weights, *model.biases]]
        gradients = [np.ones_like(parameter) for parameter in [*model.weights, *model.biases]]
        Adam(model, 0.1).update(model, gradients)
        for old, new in zip(before, [*model.weights, *model.biases], strict=True):
            self.assertTrue(np.all(new < old))


if __name__ == "__main__":
    unittest.main()
