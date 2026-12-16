from collections.abc import Callable, Sequence
from dataclasses import dataclass
from itertools import pairwise

import numpy as np
from numpy.typing import NDArray

Matrix = NDArray[np.float64]
Activation = Callable[[Matrix], Matrix]
Slope = Callable[[Matrix, Matrix], Matrix]
MATRIX_RANK = 2


class MlpError(ValueError):
    pass


def _relu(values: Matrix) -> Matrix:
    return np.maximum(values, 0.0)


def _relu_slope(values: Matrix, _activated: Matrix) -> Matrix:
    return (values > 0.0).astype(np.float64)


def _tanh(values: Matrix) -> Matrix:
    return np.tanh(values)


def _tanh_slope(_values: Matrix, activated: Matrix) -> Matrix:
    return 1.0 - activated * activated


HIDDEN: dict[str, tuple[Activation, Slope]] = {
    "relu": (_relu, _relu_slope),
    "tanh": (_tanh, _tanh_slope),
}


def sigmoid(values: Matrix) -> Matrix:
    result = np.empty_like(values)
    positive = values >= 0.0
    result[positive] = 1.0 / (1.0 + np.exp(-values[positive]))
    exponential = np.exp(values[~positive])
    result[~positive] = exponential / (1.0 + exponential)
    return result


def balanced_weights(labels: Matrix) -> Matrix:
    positives = float(labels.sum())
    total = float(labels.size)
    negatives = total - positives
    if positives == 0.0 or negatives == 0.0:
        raise MlpError("both classes are needed to weight them")
    weights = np.where(labels >= 1.0, total / (2.0 * positives), total / (2.0 * negatives))
    return np.asarray(weights, dtype=np.float64)


@dataclass(frozen=True)
class MlpConfig:
    hidden: tuple[int, ...] = (16,)
    activation: str = "relu"
    learning_rate: float = 1e-3
    weight_decay: float = 1e-4
    batch_size: int = 64
    max_epochs: int = 300
    patience: int = 20
    seed: int = 0

    def validate(self) -> None:
        if self.activation not in HIDDEN:
            raise MlpError(f"the hidden activation must be one of {', '.join(sorted(HIDDEN))}")
        if any(size < 1 for size in self.hidden):
            raise MlpError("every hidden layer needs at least one unit")
        if self.learning_rate <= 0 or self.weight_decay < 0:
            raise MlpError("the learning rate must be positive and the weight decay not negative")
        if self.batch_size < 1 or self.max_epochs < 1 or self.patience < 1:
            raise MlpError("the batch size, the epochs and the patience must be at least 1")


@dataclass(frozen=True)
class Epoch:
    number: int
    train_loss: float
    validation_loss: float


@dataclass(frozen=True)
class Fit:
    epochs: tuple[Epoch, ...]
    best_epoch: int
    stopped_early: bool


class Mlp:
    def __init__(self, inputs: int, config: MlpConfig) -> None:
        config.validate()
        if inputs < 1:
            raise MlpError("the network needs at least one input")
        self.config = config
        self.activation, self.slope = HIDDEN[config.activation]
        generator = np.random.default_rng(config.seed)
        sizes = (inputs, *config.hidden, 1)
        self.weights: list[Matrix] = []
        self.biases: list[Matrix] = []
        for index, (fan_in, fan_out) in enumerate(pairwise(sizes)):
            last = index == len(sizes) - 2
            if config.activation == "relu" and not last:
                weight = generator.normal(0.0, np.sqrt(2.0 / fan_in), (fan_out, fan_in))
            else:
                limit = np.sqrt(6.0 / (fan_in + fan_out))
                weight = generator.uniform(-limit, limit, (fan_out, fan_in))
            self.weights.append(np.asarray(weight, dtype=np.float64))
            self.biases.append(np.zeros(fan_out, dtype=np.float64))

    @property
    def inputs(self) -> int:
        return int(self.weights[0].shape[1])

    def logits(self, inputs: Matrix) -> Matrix:
        return self._forward(inputs)[0]

    def predict(self, inputs: Matrix) -> Matrix:
        return sigmoid(self.logits(inputs))

    def _forward(self, inputs: Matrix) -> tuple[Matrix, list[Matrix], list[Matrix]]:
        if inputs.ndim != MATRIX_RANK or inputs.shape[1] != self.inputs:
            raise MlpError(f"expected rows of {self.inputs} values, got shape {inputs.shape}")
        activations = [inputs]
        pre_activations: list[Matrix] = []
        current = inputs
        for index, (weight, bias) in enumerate(zip(self.weights, self.biases, strict=True)):
            summed = current @ weight.T + bias
            pre_activations.append(summed)
            current = summed if index == len(self.weights) - 1 else self.activation(summed)
            activations.append(current)
        return current[:, 0], activations, pre_activations

    def loss_and_gradients(
        self, inputs: Matrix, labels: Matrix, weights: Matrix
    ) -> tuple[float, list[Matrix], list[Matrix]]:
        logits, activations, pre_activations = self._forward(inputs)
        count = float(len(labels))
        losses = np.logaddexp(0.0, logits) - labels * logits
        decay = self.config.weight_decay
        penalty = 0.5 * decay * sum(float(np.sum(weight * weight)) for weight in self.weights)
        loss = float(np.sum(weights * losses)) / count + penalty
        delta = ((sigmoid(logits) - labels) * weights / count)[:, None]
        gradient_weights: list[Matrix] = [np.empty(0)] * len(self.weights)
        gradient_biases: list[Matrix] = [np.empty(0)] * len(self.weights)
        for index in range(len(self.weights) - 1, -1, -1):
            gradient_weights[index] = delta.T @ activations[index] + decay * self.weights[index]
            gradient_biases[index] = delta.sum(axis=0)
            if index > 0:
                delta = (delta @ self.weights[index]) * self.slope(
                    pre_activations[index - 1], activations[index]
                )
        return loss, gradient_weights, gradient_biases

    def mean_loss(self, inputs: Matrix, labels: Matrix, weights: Matrix) -> float:
        logits = self.logits(inputs)
        losses = np.logaddexp(0.0, logits) - labels * logits
        return float(np.sum(weights * losses)) / float(len(labels))

    def snapshot(self) -> tuple[list[Matrix], list[Matrix]]:
        return [weight.copy() for weight in self.weights], [bias.copy() for bias in self.biases]

    def restore(self, snapshot: tuple[list[Matrix], list[Matrix]]) -> None:
        self.weights = [weight.copy() for weight in snapshot[0]]
        self.biases = [bias.copy() for bias in snapshot[1]]


class Adam:
    def __init__(self, model: Mlp, learning_rate: float) -> None:
        self._rate = learning_rate
        self._step = 0
        self._first = [np.zeros_like(parameter) for parameter in [*model.weights, *model.biases]]
        self._second = [np.zeros_like(parameter) for parameter in [*model.weights, *model.biases]]

    def update(self, model: Mlp, gradients: Sequence[Matrix]) -> None:
        self._step += 1
        parameters = [*model.weights, *model.biases]
        for index, (parameter, gradient) in enumerate(zip(parameters, gradients, strict=True)):
            self._first[index] = 0.9 * self._first[index] + 0.1 * gradient
            self._second[index] = 0.999 * self._second[index] + 0.001 * gradient * gradient
            corrected_first = self._first[index] / (1.0 - 0.9**self._step)
            corrected_second = self._second[index] / (1.0 - 0.999**self._step)
            parameter[...] = parameter - self._rate * corrected_first / (
                np.sqrt(corrected_second) + 1e-8
            )


def blend(
    labels: Matrix, weights: Matrix, soft_targets: Matrix, teacher_weight: float
) -> tuple[Matrix, Matrix]:
    if not 0.0 <= teacher_weight < 1.0:
        raise MlpError("the teacher weight must be at least 0 and below 1")
    if soft_targets.shape != labels.shape:
        raise MlpError("every example needs a teacher target")
    label_part = (1.0 - teacher_weight) * weights
    total = label_part + teacher_weight
    targets = (label_part * labels + teacher_weight * soft_targets) / total
    return np.asarray(targets, dtype=np.float64), np.asarray(total, dtype=np.float64)


def fit(
    model: Mlp,
    train_inputs: Matrix,
    train_labels: Matrix,
    validation_inputs: Matrix,
    validation_labels: Matrix,
    *,
    soft_targets: Matrix | None = None,
    teacher_weight: float = 0.0,
) -> Fit:
    config = model.config
    train_weights = balanced_weights(train_labels)
    if soft_targets is not None and teacher_weight > 0.0:
        train_labels, train_weights = blend(
            train_labels, train_weights, soft_targets, teacher_weight
        )
    validation_weights = balanced_weights(validation_labels)
    generator = np.random.default_rng(config.seed + 1)
    optimizer = Adam(model, config.learning_rate)
    best_loss = model.mean_loss(validation_inputs, validation_labels, validation_weights)
    best_state = model.snapshot()
    best_epoch = 0
    history: list[Epoch] = []
    stopped_early = False
    rows = len(train_labels)
    for number in range(1, config.max_epochs + 1):
        order = generator.permutation(rows)
        for start in range(0, rows, config.batch_size):
            batch = order[start : start + config.batch_size]
            _, gradient_weights, gradient_biases = model.loss_and_gradients(
                train_inputs[batch], train_labels[batch], train_weights[batch]
            )
            optimizer.update(model, [*gradient_weights, *gradient_biases])
        train_loss = model.mean_loss(train_inputs, train_labels, train_weights)
        validation_loss = model.mean_loss(validation_inputs, validation_labels, validation_weights)
        history.append(Epoch(number, train_loss, validation_loss))
        if validation_loss < best_loss:
            best_loss = validation_loss
            best_state = model.snapshot()
            best_epoch = number
        elif number - best_epoch >= config.patience:
            stopped_early = True
            break
    model.restore(best_state)
    return Fit(tuple(history), best_epoch, stopped_early)
