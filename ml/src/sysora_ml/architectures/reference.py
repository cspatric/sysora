from collections.abc import Callable, Mapping, Sequence

import numpy as np
from numpy.typing import NDArray

from ..training.mlp import sigmoid

Array = NDArray[np.float64]
Weights = Mapping[str, Array]
ACTIVATIONS: dict[str, Callable[[Array], Array]] = {
    "identity": lambda values: values,
    "relu": lambda values: np.maximum(values, 0.0),
    "tanh": np.tanh,
    "sigmoid": sigmoid,
}


def dense(weights: Weights, activations: Sequence[str], values: Array) -> Array:
    for index, name in enumerate(activations):
        weight = weights[f"layers.{index}.weight"]
        bias = weights[f"layers.{index}.bias"]
        values = ACTIVATIONS[name](weight @ values + bias)
    return values


def gru(weights: Weights, activations: Sequence[str], flat: Array, channels: int) -> Array:
    steps = flat.shape[0] // channels
    series = flat.reshape(channels, steps)
    w_ih = weights["gru.weight_ih"]
    w_hh = weights["gru.weight_hh"]
    b_ih = weights["gru.bias_ih"]
    b_hh = weights["gru.bias_hh"]
    hidden = w_hh.shape[1]
    state = np.zeros(hidden)
    for step in range(steps):
        gate_in = w_ih @ series[:, step] + b_ih
        gate_hidden = w_hh @ state + b_hh
        reset = sigmoid(gate_in[:hidden] + gate_hidden[:hidden])
        update = sigmoid(gate_in[hidden : 2 * hidden] + gate_hidden[hidden : 2 * hidden])
        candidate = np.tanh(gate_in[2 * hidden :] + reset * gate_hidden[2 * hidden :])
        state = (1.0 - update) * candidate + update * state
    return dense(weights, activations, state)


def tcn(weights: Weights, activations: Sequence[str], flat: Array, channels: int) -> Array:
    steps = flat.shape[0] // channels
    series = flat.reshape(channels, steps)
    layer = 0
    while f"tcn.{layer}.weight" in weights:
        kernel = weights[f"tcn.{layer}.weight"]
        bias = weights[f"tcn.{layer}.bias"]
        outputs, _inputs, width = kernel.shape
        dilation = 2**layer
        result = np.zeros((outputs, steps))
        for step in range(steps):
            total = bias.copy()
            for tap in range(width):
                source = step - (width - 1 - tap) * dilation
                if source >= 0:
                    total = total + kernel[:, :, tap] @ series[:, source]
            result[:, step] = np.maximum(total, 0.0)
        series = result
        layer += 1
    return dense(weights, activations, series[:, steps - 1])


def autoencoder_error(weights: Weights, activations: Sequence[str], values: Array) -> float:
    rebuilt = dense(weights, activations, values)
    return float(np.mean((values - rebuilt) ** 2))
