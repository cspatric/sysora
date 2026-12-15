from pathlib import Path

from .manifest import InputSpec, Thresholds
from .network import Layer, Network
from .pack import PackBuilder, feature

NAME = "contract-fixture"
VERSION = "0.0.1"
MODEL_ID = "nano-contract"
EXPECTATIONS_FILE = "expected.toml"


def _weight(row: int, column: int) -> float:
    return ((row * 7 + column * 3) % 9 - 4) / 8


LAYERS: tuple[tuple[int, int, str], ...] = (
    (5, 6, "tanh"),
    (4, 5, "identity"),
    (3, 4, "relu"),
    (1, 3, "sigmoid"),
)


def network() -> Network:
    layers = []
    for index, (outputs, inputs, activation) in enumerate(LAYERS):
        layers.append(
            Layer(
                weight=tuple(
                    tuple(_weight(index * 11 + row, column) for column in range(inputs))
                    for row in range(outputs)
                ),
                bias=tuple((row - index) / 8 for row in range(outputs)),
                activation=activation,
            )
        )
    return Network(tuple(layers))


def spec() -> InputSpec:
    return InputSpec(
        window=3,
        interval_ms=1_000,
        features=(
            feature("mem.used_percent", 50.0, 20.0),
            feature("pressure.some_avg10", 1.0, 4.0, resource="memory"),
        ),
    )


def builder() -> PackBuilder:
    pack = PackBuilder(NAME, VERSION)
    pack.add(
        id=MODEL_ID,
        tier="nano",
        domain="memory",
        network=network(),
        input=spec(),
        thresholds=Thresholds(warning=0.6, critical=0.9),
        license="Apache-2.0",
        source="https://github.com/cspatric/sysora",
    )
    return pack


CASES: tuple[tuple[float, ...], ...] = (
    (0.0, 0.0, 0.0, 0.0, 0.0, 0.0),
    (1.0, 1.0, 1.0, 1.0, 1.0, 1.0),
    (-1.0, 0.5, 2.0, -0.5, 1.5, -2.0),
    (3.0, -3.0, 0.25, 0.75, -1.25, 2.5),
)

NORMALIZATION: tuple[tuple[int, float], ...] = ((0, 70.0), (0, 50.0), (0, 1e9), (1, -1e9), (1, 5.0))


def expectations() -> str:
    model = network()
    lines = [f'model = "{MODEL_ID}"']
    for values in CASES:
        output = model.predict(values)[0]
        listed = ", ".join(repr(value) for value in values)
        lines += ["", "[[case]]", f"input = [{listed}]", f"output = {output!r}"]
    features = spec().features
    for index, raw in NORMALIZATION:
        normalized = features[index].normalize(raw)
        lines += [
            "",
            "[[normalization]]",
            f"feature = {index}",
            f"raw = {raw!r}",
            f"normalized = {normalized!r}",
        ]
    return "\n".join(lines) + "\n"


def write(directory: Path) -> None:
    builder().write(directory)
    (directory / EXPECTATIONS_FILE).write_text(expectations(), encoding="utf-8")
