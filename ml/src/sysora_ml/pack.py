import hashlib
import tomllib
from dataclasses import dataclass
from pathlib import Path

from .manifest import Feature, InputSpec, Manifest, ManifestError, ModelEntry, Thresholds
from .network import Network
from .safetensors_io import dumps

MANIFEST_FILE = "manifest.toml"
WEIGHTS_SUFFIX = ".safetensors"


@dataclass(frozen=True)
class Problem:
    model: str
    message: str


class PackBuilder:
    def __init__(self, name: str, version: str) -> None:
        self._name = name
        self._version = version
        self._entries: list[ModelEntry] = []
        self._blobs: dict[str, bytes] = {}

    def add(
        self,
        *,
        id: str,
        tier: str,
        domain: str,
        network: Network,
        input: InputSpec,
        thresholds: Thresholds,
        license: str,
        source: str | None = None,
    ) -> None:
        if network.inputs != input.input_len:
            raise ManifestError(
                f"{id}: the network takes {network.inputs} inputs but the window and features "
                f"describe {input.input_len}"
            )
        if network.outputs != 1:
            raise ManifestError(f"{id}: a model must produce exactly one score")
        blob = dumps(network.tensors())
        file = f"{id}{WEIGHTS_SUFFIX}"
        self._entries.append(
            ModelEntry(
                id=id,
                tier=tier,
                domain=domain,
                file=file,
                sha256=hashlib.sha256(blob).hexdigest(),
                activations=network.activations,
                license=license,
                input=input,
                thresholds=thresholds,
                source=source,
            )
        )
        self._blobs[file] = blob

    def manifest(self) -> Manifest:
        manifest = Manifest(self._name, self._version, tuple(self._entries))
        manifest.validate()
        return manifest

    def write(self, directory: Path) -> Manifest:
        manifest = self.manifest()
        text = manifest.render()
        directory.mkdir(parents=True, exist_ok=True)
        for file, blob in self._blobs.items():
            (directory / file).write_bytes(blob)
        (directory / MANIFEST_FILE).write_text(text, encoding="utf-8")
        return manifest


def verify(directory: Path) -> list[Problem]:
    path = directory / MANIFEST_FILE
    try:
        document = tomllib.loads(path.read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError) as error:
        return [Problem("", f"cannot read {path}: {error}")]
    problems: list[Problem] = []
    for entry in document.get("model", []):
        identifier = entry.get("id", "")
        file = entry.get("file", "")
        if not file or "/" in file or "\\" in file:
            problems.append(Problem(identifier, f"unsafe file name {file!r}"))
            continue
        try:
            actual = hashlib.sha256((directory / file).read_bytes()).hexdigest()
        except OSError as error:
            problems.append(Problem(identifier, f"cannot read {file}: {error}"))
            continue
        if actual != str(entry.get("sha256", "")).lower():
            problems.append(Problem(identifier, "the digest does not match"))
    return problems


def feature(series: str, mean: float, std: float, **labels: str) -> Feature:
    return Feature(series=series, mean=mean, std=std, labels=labels)
