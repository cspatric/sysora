import math
import re
from collections.abc import Mapping
from dataclasses import dataclass, field

from .network import ACTIVATIONS

SCHEMA = 1
TIERS = ("nano", "predictor", "embedding", "verifier")
ARCHITECTURE = "mlp"
BARE_KEY = re.compile(r"^[A-Za-z0-9_-]+$")
SHA256 = re.compile(r"^[0-9a-fA-F]{64}$")


class ManifestError(ValueError):
    pass


def _string(value: str) -> str:
    escaped = value.replace("\\", "\\\\").replace('"', '\\"')
    escaped = escaped.replace("\n", "\\n").replace("\t", "\\t").replace("\r", "\\r")
    return f'"{escaped}"'


def _key(value: str) -> str:
    return value if BARE_KEY.match(value) else _string(value)


def _number(value: float) -> str:
    return repr(float(value))


@dataclass(frozen=True)
class Feature:
    series: str
    mean: float
    std: float
    labels: Mapping[str, str] = field(default_factory=dict)

    def validate(self, index: int) -> None:
        if not self.series.strip():
            raise ManifestError(f"feature {index} has an empty series name")
        if not (math.isfinite(self.mean) and math.isfinite(self.std) and self.std > 0):
            raise ManifestError(f"feature {index} cannot be normalized: std must be positive")

    def normalize(self, raw: float, clip: float = 10.0) -> float:
        return max(-clip, min(clip, (raw - self.mean) / self.std))


@dataclass(frozen=True)
class InputSpec:
    window: int
    features: tuple[Feature, ...]
    interval_ms: int | None = None

    @property
    def input_len(self) -> int:
        return self.window * len(self.features)

    def validate(self) -> None:
        if self.window < 1:
            raise ManifestError("the window must hold at least one point")
        if not self.features:
            raise ManifestError("a model needs at least one feature")
        if self.interval_ms is not None and self.interval_ms < 1:
            raise ManifestError("the interval must be at least one millisecond")
        for index, feature in enumerate(self.features):
            feature.validate(index)


@dataclass(frozen=True)
class Thresholds:
    warning: float
    critical: float

    def validate(self) -> None:
        finite = math.isfinite(self.warning) and math.isfinite(self.critical)
        if not (finite and 0 < self.warning <= self.critical <= 1):
            raise ManifestError("thresholds must satisfy 0 < warning <= critical <= 1")


@dataclass(frozen=True)
class ModelEntry:
    id: str
    tier: str
    domain: str
    file: str
    sha256: str
    activations: tuple[str, ...]
    license: str
    input: InputSpec
    thresholds: Thresholds
    architecture: str = ARCHITECTURE
    source: str | None = None

    def validate(self) -> None:
        if not self.id.strip():
            raise ManifestError("a model needs an id")
        if self.tier not in TIERS:
            raise ManifestError(f"{self.id}: tier must be one of {', '.join(TIERS)}")
        if not self.file or "/" in self.file or "\\" in self.file or self.file in {".", ".."}:
            raise ManifestError(f"{self.id}: file must be a plain file name, got {self.file!r}")
        if not SHA256.match(self.sha256):
            raise ManifestError(f"{self.id}: sha256 must be 64 hexadecimal characters")
        unknown = [name for name in self.activations if name not in ACTIVATIONS]
        if unknown:
            raise ManifestError(f"{self.id}: unknown activations {unknown}")
        self.input.validate()
        self.thresholds.validate()


@dataclass(frozen=True)
class Manifest:
    name: str
    version: str
    models: tuple[ModelEntry, ...]

    def validate(self) -> None:
        seen: set[str] = set()
        for entry in self.models:
            entry.validate()
            if entry.id in seen:
                raise ManifestError(f"the id {entry.id!r} is used twice")
            seen.add(entry.id)

    def render(self) -> str:
        self.validate()
        lines = [
            f"schema = {SCHEMA}",
            f"name = {_string(self.name)}",
            f"version = {_string(self.version)}",
        ]
        for entry in self.models:
            lines += ["", "[[model]]", *_entry_lines(entry)]
        return "\n".join(lines) + "\n"


def _entry_lines(entry: ModelEntry) -> list[str]:
    activations = ", ".join(_string(name) for name in entry.activations)
    lines = [
        f"id = {_string(entry.id)}",
        f"tier = {_string(entry.tier)}",
        f"domain = {_string(entry.domain)}",
        f"file = {_string(entry.file)}",
        f"sha256 = {_string(entry.sha256.lower())}",
        f"architecture = {_string(entry.architecture)}",
        f"activations = [{activations}]",
        f"license = {_string(entry.license)}",
    ]
    if entry.source is not None:
        lines.append(f"source = {_string(entry.source)}")
    thresholds = entry.thresholds
    lines.append(
        f"thresholds = {{ warning = {_number(thresholds.warning)}, "
        f"critical = {_number(thresholds.critical)} }}"
    )
    lines += ["", "[model.input]", f"window = {entry.input.window}"]
    if entry.input.interval_ms is not None:
        lines.append(f"interval_ms = {entry.input.interval_ms}")
    for feature in entry.input.features:
        lines += ["", "[[model.input.features]]", f"series = {_string(feature.series)}"]
        if feature.labels:
            pairs = ", ".join(
                f"{_key(key)} = {_string(value)}" for key, value in sorted(feature.labels.items())
            )
            lines.append(f"labels = {{ {pairs} }}")
        lines += [f"mean = {_number(feature.mean)}", f"std = {_number(feature.std)}"]
    return lines
