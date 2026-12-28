from dataclasses import dataclass
from pathlib import Path

from .errors import RefusalError
from .manifest import ManifestError, RunManifest, read_manifest

TRACE = "trace.jsonl"
TIMELINE = "timeline.toml"
ALERTS = "alerts.jsonl"
CONFIG = "sysora.toml"
MANIFEST = "run.toml"
MAXIMUM_DEPTH = 3
COMPARED_FIELDS = ("agent.version", "agent.sha256", "agent.config_sha256")
SHORT = 12


@dataclass(frozen=True)
class RunDir:
    name: str
    path: Path
    manifest: RunManifest

    @property
    def trace(self) -> Path:
        return self.path / TRACE

    @property
    def timeline(self) -> Path:
        return self.path / TIMELINE

    @property
    def alerts(self) -> Path:
        return self.path / ALERTS

    @property
    def config(self) -> Path:
        return self.path / CONFIG


def _directories(root: Path) -> list[Path]:
    found: set[Path] = set()
    for name in (TRACE, MANIFEST):
        for path in root.rglob(name):
            if len(path.relative_to(root).parts) <= MAXIMUM_DEPTH:
                found.add(path.parent)
    return sorted(found, key=lambda path: path.relative_to(root).as_posix())


def discover(root: Path) -> list[RunDir]:
    if not root.is_dir():
        raise RefusalError(f"{root} is not a directory of runs")
    runs: list[RunDir] = []
    for directory in _directories(root):
        relative = directory.relative_to(root).as_posix()
        name = directory.name if relative == "." else relative
        manifest_path = directory / MANIFEST
        if not manifest_path.is_file():
            raise RefusalError(
                f"run {name} has no {MANIFEST}, so the agent version and configuration it was "
                "recorded with are unknown and the report will not compare it"
            )
        try:
            manifest = read_manifest(manifest_path, directory.name)
        except ManifestError as error:
            raise RefusalError(f"run {name}: {error}") from error
        runs.append(RunDir(name, directory, manifest))
    return runs


def _value(run: RunDir, field: str) -> str:
    agent = run.manifest.agent
    return {
        "agent.version": agent.version,
        "agent.sha256": agent.sha256,
        "agent.config_sha256": agent.config_sha256,
    }[field]


def ensure_comparable(runs: list[RunDir]) -> None:
    problems: list[str] = []
    for field in COMPARED_FIELDS:
        groups: dict[str, list[str]] = {}
        for run in runs:
            groups.setdefault(_value(run, field), []).append(run.name)
        if len(groups) > 1:
            parts = "; ".join(
                f"{value[:SHORT]}: {', '.join(sorted(names))}"
                for value, names in sorted(groups.items())
            )
            problems.append(f"{field} differs ({parts})")
    if problems:
        raise RefusalError(
            "the runs were not recorded with the same agent version and configuration, "
            "so they cannot be compared: " + "; ".join(problems)
        )
