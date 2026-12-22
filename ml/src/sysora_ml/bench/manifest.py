import tomllib
from collections.abc import Mapping
from dataclasses import dataclass
from pathlib import Path

from .errors import BenchError

RUN_SCHEMA = 1
COMPLETE = "complete"
STATUSES = frozenset({COMPLETE, "interrupted", "failed"})
KINDS = frozenset({"fault", "fault-free", "mixed"})


class ManifestError(BenchError):
    pass


@dataclass(frozen=True)
class AgentInfo:
    version: str
    sha256: str
    config_sha256: str
    namespaces: tuple[str, ...]


@dataclass(frozen=True)
class HostInfo:
    environment: str | None
    kernel: str | None
    cpus: int | None
    memory_mib: int | None
    load_start: float | None
    load_end: float | None
    reliable: bool | None
    unreliable_reasons: tuple[str, ...]


@dataclass(frozen=True)
class CostInfo:
    duration_seconds: float | None
    cpu_seconds: float | None
    peak_rss_kib: float | None
    threads: float | None
    voluntary_context_switches: float | None
    written_bytes: float | None


@dataclass(frozen=True)
class RunManifest:
    name: str
    status: str
    campaign: str | None
    scenario: str | None
    kind: str | None
    faults: tuple[str, ...]
    mechanisms: tuple[str, ...]
    split: str | None
    interval_seconds: float | None
    seed: int | None
    agent: AgentInfo
    host: HostInfo
    cost: CostInfo

    @property
    def complete(self) -> bool:
        return self.status == COMPLETE

    @property
    def unreliable(self) -> bool:
        return self.host.reliable is False


class _Table:
    def __init__(self, data: object, where: str) -> None:
        if not isinstance(data, Mapping):
            raise ManifestError(f"{where} must be a table")
        self._data = data
        self._where = where

    def _fail(self, key: str, wanted: str) -> ManifestError:
        return ManifestError(f"{self._where}.{key} must be {wanted}")

    def text(self, key: str, *, required: bool = False) -> str | None:
        value = self._data.get(key)
        if value is None:
            if required:
                raise ManifestError(f"{self._where}.{key} is missing")
            return None
        if not isinstance(value, str) or not value.strip():
            raise self._fail(key, "a non-empty string")
        return value

    def whole(self, key: str) -> int | None:
        value = self._data.get(key)
        if value is None:
            return None
        if isinstance(value, bool) or not isinstance(value, int):
            raise self._fail(key, "a whole number")
        return value

    def number(self, key: str) -> float | None:
        value = self._data.get(key)
        if value is None:
            return None
        if isinstance(value, bool) or not isinstance(value, int | float):
            raise self._fail(key, "a number")
        return float(value)

    def flag(self, key: str) -> bool | None:
        value = self._data.get(key)
        if value is None:
            return None
        if not isinstance(value, bool):
            raise self._fail(key, "true or false")
        return value

    def texts(self, key: str) -> tuple[str, ...]:
        value = self._data.get(key, [])
        if not isinstance(value, list) or not all(isinstance(item, str) for item in value):
            raise self._fail(key, "a list of strings")
        return tuple(value)

    def table(self, key: str) -> "_Table":
        return _Table(self._data.get(key, {}), f"{self._where}.{key}")


def parse_manifest(text: str, fallback_name: str) -> RunManifest:
    try:
        document = tomllib.loads(text)
    except tomllib.TOMLDecodeError as error:
        raise ManifestError(f"run.toml is not valid TOML: {error}") from error
    root = _Table(document, "run.toml")
    if root.whole("schema") != RUN_SCHEMA:
        raise ManifestError(
            f"run.toml has schema {document.get('schema')!r}, this reader supports {RUN_SCHEMA}"
        )
    status = root.text("status", required=True)
    if status not in STATUSES:
        raise ManifestError(f"run.toml status {status!r} is not one of {sorted(STATUSES)}")
    kind = root.text("kind")
    if kind is not None and kind not in KINDS:
        raise ManifestError(f"run.toml kind {kind!r} is not one of {sorted(KINDS)}")
    agent = root.table("agent")
    host = root.table("host")
    cost = root.table("cost")
    return RunManifest(
        name=root.text("name") or fallback_name,
        status=status,
        campaign=root.text("campaign"),
        scenario=root.text("scenario"),
        kind=kind,
        faults=root.texts("faults"),
        mechanisms=root.texts("mechanisms"),
        split=root.text("split"),
        interval_seconds=root.number("interval_seconds"),
        seed=root.whole("seed"),
        agent=AgentInfo(
            version=agent.text("version", required=True) or "",
            sha256=agent.text("sha256", required=True) or "",
            config_sha256=agent.text("config_sha256", required=True) or "",
            namespaces=agent.texts("namespaces"),
        ),
        host=HostInfo(
            environment=host.text("environment"),
            kernel=host.text("kernel"),
            cpus=host.whole("cpus"),
            memory_mib=host.whole("memory_mib"),
            load_start=host.number("load_start"),
            load_end=host.number("load_end"),
            reliable=host.flag("reliable"),
            unreliable_reasons=host.texts("unreliable_reasons"),
        ),
        cost=CostInfo(
            duration_seconds=cost.number("duration_seconds"),
            cpu_seconds=cost.number("cpu_seconds"),
            peak_rss_kib=cost.number("peak_rss_kib"),
            threads=cost.number("threads"),
            voluntary_context_switches=cost.number("voluntary_context_switches"),
            written_bytes=cost.number("written_bytes"),
        ),
    )


def read_manifest(path: Path, fallback_name: str) -> RunManifest:
    return parse_manifest(path.read_text(encoding="utf-8"), fallback_name)
