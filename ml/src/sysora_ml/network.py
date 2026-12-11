import math
from collections.abc import Callable, Sequence
from dataclasses import dataclass

from .safetensors_io import Tensor


class NetworkError(ValueError):
    pass


def _sigmoid(value: float) -> float:
    if value >= 0:
        return 1.0 / (1.0 + math.exp(-value))
    exponential = math.exp(value)
    return exponential / (1.0 + exponential)


ACTIVATIONS: dict[str, Callable[[float], float]] = {
    "identity": lambda value: value,
    "relu": lambda value: max(value, 0.0),
    "tanh": math.tanh,
    "sigmoid": _sigmoid,
}


@dataclass(frozen=True)
class Layer:
    weight: tuple[tuple[float, ...], ...]
    bias: tuple[float, ...]
    activation: str

    def __post_init__(self) -> None:
        if self.activation not in ACTIVATIONS:
            raise NetworkError(f"unknown activation {self.activation!r}")
        if not self.weight or not self.weight[0]:
            raise NetworkError("a layer needs at least one input and one output")
        if any(len(row) != len(self.weight[0]) for row in self.weight):
            raise NetworkError("the weight rows have different lengths")
        if len(self.bias) != len(self.weight):
            raise NetworkError(f"{len(self.weight)} outputs but {len(self.bias)} bias values")

    @property
    def inputs(self) -> int:
        return len(self.weight[0])

    @property
    def outputs(self) -> int:
        return len(self.weight)

    def apply(self, values: Sequence[float]) -> list[float]:
        activate = ACTIVATIONS[self.activation]
        return [
            activate(sum(w * v for w, v in zip(row, values, strict=True)) + bias)
            for row, bias in zip(self.weight, self.bias, strict=True)
        ]


@dataclass(frozen=True)
class Network:
    layers: tuple[Layer, ...]

    def __post_init__(self) -> None:
        if not self.layers:
            raise NetworkError("a network needs at least one layer")
        for index, (previous, following) in enumerate(
            zip(self.layers, self.layers[1:], strict=False)
        ):
            if previous.outputs != following.inputs:
                raise NetworkError(
                    f"layer {index} produces {previous.outputs} values "
                    f"but layer {index + 1} takes {following.inputs}"
                )

    @property
    def inputs(self) -> int:
        return self.layers[0].inputs

    @property
    def outputs(self) -> int:
        return self.layers[-1].outputs

    @property
    def activations(self) -> tuple[str, ...]:
        return tuple(layer.activation for layer in self.layers)

    def predict(self, values: Sequence[float]) -> list[float]:
        if len(values) != self.inputs:
            raise NetworkError(f"expected {self.inputs} inputs, got {len(values)}")
        current = list(values)
        for layer in self.layers:
            current = layer.apply(current)
        return current

    def tensors(self) -> dict[str, Tensor]:
        tensors: dict[str, Tensor] = {}
        for index, layer in enumerate(self.layers):
            flat = tuple(value for row in layer.weight for value in row)
            tensors[f"layers.{index}.weight"] = Tensor((layer.outputs, layer.inputs), flat)
            tensors[f"layers.{index}.bias"] = Tensor((layer.outputs,), layer.bias)
        return tensors

    @classmethod
    def from_tensors(cls, tensors: dict[str, Tensor], activations: Sequence[str]) -> "Network":
        layers = []
        for index, activation in enumerate(activations):
            weight = tensors[f"layers.{index}.weight"]
            bias = tensors[f"layers.{index}.bias"]
            outputs, inputs = weight.shape
            rows = tuple(
                tuple(weight.values[row * inputs : (row + 1) * inputs]) for row in range(outputs)
            )
            layers.append(Layer(rows, tuple(bias.values), activation))
        return cls(tuple(layers))
