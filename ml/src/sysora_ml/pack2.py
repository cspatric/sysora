import hashlib
from collections.abc import Sequence
from dataclasses import dataclass
from pathlib import Path

from .calibration import Calibration
from .features import SPEC_ID, SPEC_VERSION, FeatureDef, FeatureSet
from .manifest import ManifestError, _key, _number, _string

SCHEMA_V2 = 2
MODES = ("active", "shadow")
PRECISIONS = ("f32", "f16")
ARCHITECTURES = ("mlp", "gru", "tcn", "autoencoder")


@dataclass(frozen=True)
class Output2:
    name: str
    calibration: Calibration
    thresholds: tuple[float, float] | None = None


@dataclass(frozen=True)
class Entry2:
    id: str
    tier: str
    domain: str
    architecture: str
    activations: Sequence[str]
    license: str
    features: Sequence[FeatureDef]
    outputs: Sequence[Output2]
    blob: bytes
    precision: str = "f32"
    mode: str = "active"
    version: str | None = None
    card: str | None = None
    source: str | None = None
    interval_ms: int | None = None

    def validate(self) -> None:
        if not self.id.strip():
            raise ManifestError("a model needs an id")
        if self.architecture not in ARCHITECTURES:
            raise ManifestError(f"{self.id}: unknown architecture {self.architecture!r}")
        if self.mode not in MODES or self.precision not in PRECISIONS:
            raise ManifestError(f"{self.id}: unknown mode or precision")
        if not self.outputs:
            raise ManifestError(f"{self.id}: a model needs at least one output")
        names = [output.name for output in self.outputs]
        if len(set(names)) != len(names) or not all(name.strip() for name in names):
            raise ManifestError(f"{self.id}: output names must be unique and not empty")
        for output in self.outputs:
            output.calibration.validate()
            if output.thresholds is not None:
                warning, critical = output.thresholds
                if not 0 < warning <= critical <= 1:
                    raise ManifestError(f"{self.id}: thresholds need 0 < warning <= critical <= 1")
        FeatureSet(self.features)


def _scalar(value: object) -> str:
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, (int, float)):
        return _number(value) if isinstance(value, float) else str(value)
    return _string(str(value))


def _feature_lines(feature: FeatureDef) -> list[str]:
    lines = ["[[model.input.features]]"]
    for key, value in feature.to_mapping().items():
        if key == "labels":
            pairs = ", ".join(f"{_key(name)} = {_string(text)}" for name, text in value.items())
            lines.append(f"labels = {{ {pairs} }}")
        elif isinstance(value, list):
            lines.append(f"{key} = [{', '.join(_scalar(item) for item in value)}]")
        else:
            lines.append(f"{key} = {_scalar(value)}")
    return lines


def _calibration(calibration: Calibration) -> str:
    mapping = calibration.to_mapping()
    pairs = []
    for key, value in mapping.items():
        if isinstance(value, list):
            pairs.append(f"{key} = [{', '.join(_number(item) for item in value)}]")
        else:
            pairs.append(f"{key} = {_scalar(value)}")
    return "{ " + ", ".join(pairs) + " }"


def _entry_lines(entry: Entry2, file: str, digest: str) -> list[str]:
    lines = [
        "[[model]]",
        f"id = {_string(entry.id)}",
        f"tier = {_string(entry.tier)}",
        f"domain = {_string(entry.domain)}",
        f"file = {_string(file)}",
        f"sha256 = {_string(digest)}",
        f"architecture = {_string(entry.architecture)}",
        f"precision = {_string(entry.precision)}",
        f"activations = [{', '.join(_string(name) for name in entry.activations)}]",
        f"license = {_string(entry.license)}",
        f"mode = {_string(entry.mode)}",
    ]
    if entry.version is not None:
        lines.append(f"version = {_string(entry.version)}")
    if entry.card is not None:
        lines.append(f"card = {_string(entry.card)}")
    if entry.source is not None:
        lines.append(f"source = {_string(entry.source)}")
    lines += ["", "[model.input]", f"spec = {_string(SPEC_ID)}", f"spec_version = {SPEC_VERSION}"]
    if entry.interval_ms is not None:
        lines.append(f"interval_ms = {entry.interval_ms}")
    for feature in entry.features:
        lines += ["", *_feature_lines(feature)]
    for output in entry.outputs:
        lines += ["", "[[model.outputs]]", f"name = {_string(output.name)}"]
        if output.thresholds is not None:
            warning, critical = output.thresholds
            lines.append(
                f"thresholds = {{ warning = {_number(warning)}, critical = {_number(critical)} }}"
            )
        lines.append(f"calibration = {_calibration(output.calibration)}")
    return lines


def render_manifest(name: str, version: str, entries: Sequence[Entry2], card: str | None) -> str:
    ids = [entry.id for entry in entries]
    if len(set(ids)) != len(ids):
        raise ManifestError("a model id is used twice")
    lines = [f"schema = {SCHEMA_V2}", f"name = {_string(name)}", f"version = {_string(version)}"]
    if card is not None:
        lines.append(f"card = {_string(card)}")
    for entry in entries:
        entry.validate()
        file = f"{entry.id}.safetensors"
        digest = hashlib.sha256(entry.blob).hexdigest()
        lines += ["", *_entry_lines(entry, file, digest)]
    return "\n".join(lines) + "\n"


def write_pack(
    directory: Path, name: str, version: str, entries: Sequence[Entry2], card_text: str | None
) -> None:
    card_file = "MODEL_CARD.md" if card_text is not None else None
    manifest = render_manifest(name, version, entries, card_file)
    directory.mkdir(parents=True, exist_ok=True)
    for entry in entries:
        (directory / f"{entry.id}.safetensors").write_bytes(entry.blob)
    if card_text is not None:
        (directory / "MODEL_CARD.md").write_text(card_text, encoding="utf-8")
    (directory / "manifest.toml").write_text(manifest, encoding="utf-8")
