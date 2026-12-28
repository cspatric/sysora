import datetime
import re
import tomllib
from collections.abc import Mapping
from pathlib import Path
from typing import Any

from ..privacy import KINDS as PRIVACY_KINDS
from ..provenance import DOMAINS, IDENTIFIER, INCIDENT_SOURCES, TERMS, is_license_like
from ..strict import Problems, Section
from .check import check_traces, check_trajectories
from .model import (
    CARD_KINDS,
    CARD_SCHEMA,
    CARD_SOURCES,
    PURPOSES,
    Card,
    Common,
    GatesApplied,
    Generator,
    GroupSplit,
    HostClass,
    IncidentEntry,
    InjectedFault,
    Recording,
    RedactionSummary,
    RepositoryEntry,
    RunSplit,
    Synthetic,
    TraceCard,
    TrajectoryCard,
    UnreadableCardError,
)
from .scan import scan_document

MAXIMUM_CARD_BYTES = 1_048_576
PLACEHOLDER_DATE = datetime.date(1970, 1, 1)
DATASET_NAME = re.compile(r"[a-z0-9][a-z0-9._\-]{0,63}")
VERSION = re.compile(r"\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.\-]+)?")
SPLIT_NAME = re.compile(r"[a-z][a-z0-9_]{0,31}")
MECHANISM = re.compile(r"[A-Za-z][A-Za-z0-9_.\-]{0,63}")
LONG_TEXT = 16_384
ITEMS = 50_000


def _license(section: Section, key: str) -> str:
    found = section.text(key, limit=256)
    if found and not is_license_like(found):
        section.problems.add(
            f"{section.name(key)} must be an SPDX license expression or a LicenseRef-* identifier"
        )
        return ""
    return found


def _identifiers(section: Section, key: str, *, allow_empty: bool = False) -> tuple[str, ...]:
    found = section.strings(key, items=ITEMS, length=128, unique=True, allow_empty=allow_empty)
    for item in found:
        if not IDENTIFIER.fullmatch(item):
            section.problems.add(f"{section.name(key)} has {item!r}, which is not a plain name")
            return ()
    return found


def _identifier(section: Section, key: str) -> str:
    return section.pattern(key, IDENTIFIER, "a plain name of letters, digits, dots, dashes")


def _synthetic(root: Section, source: str) -> Synthetic | None:
    table = root.optional_table("synthetic")
    if source == "synthetic" and table is None:
        root.problems.add("synthetic is required when source is synthetic")
    if source in {"lab", "real"} and table is not None:
        root.problems.add(f"synthetic cannot be given when source is {source}")
    if table is None:
        return None
    return Synthetic(generator=table.text("generator", limit=LONG_TEXT), seed=table.integer("seed"))


def _common(root: Section, source: str) -> Common:
    return Common(
        name=root.pattern("name", DATASET_NAME, "lowercase letters, digits, dots and dashes"),
        version=root.pattern("version", VERSION, "a version such as 0.1.0"),
        created=root.date("created") or PLACEHOLDER_DATE,
        description=root.text("description", limit=LONG_TEXT),
        license=_license(root, "license"),
        source=source,
        privacy=root.text("privacy", limit=LONG_TEXT),
        known_gaps=root.strings("known_gaps", items=200, length=2_048, allow_empty=False),
        synthetic=_synthetic(root, source),
    )


def _recording(root: Section, source: str) -> Recording:
    table = root.table("recording")
    start = table.optional_date("from")
    end = table.optional_date("to")
    if source != "synthetic" and (start is None or end is None):
        table.problems.add(
            "recording.from and recording.to are required unless the source is synthetic"
        )
    return Recording(
        tool=table.text("tool", limit=128),
        tool_version=table.text("tool_version", limit=128),
        interval_ms=table.integer("interval_ms", minimum=1),
        start=start,
        end=end,
    )


def _hosts(root: Section) -> tuple[HostClass, ...]:
    hosts: list[HostClass] = []
    for table in root.tables("host_class", required=False):
        hosts.append(
            HostClass(
                name=_identifier(table, "name"),
                count=table.integer("count", minimum=1),
                description=table.text("description", limit=LONG_TEXT),
                cpu_cores=table.optional_integer("cpu_cores", minimum=1),
                memory_mib=table.optional_integer("memory_mib", minimum=1),
                os=table.optional_text("os", limit=128),
                kernel=table.optional_text("kernel", limit=128),
            )
        )
    return tuple(hosts)


def _faults(root: Section) -> tuple[InjectedFault, ...]:
    faults: list[InjectedFault] = []
    for table in root.tables("fault", required=False):
        faults.append(
            InjectedFault(
                mechanism=table.pattern("mechanism", MECHANISM, "a name such as memory_leak"),
                domain=table.choice("domain", DOMAINS),
                runs=_identifiers(table, "runs"),
                description=table.optional_text("description", limit=LONG_TEXT),
            )
        )
    return tuple(faults)


def _split_names(table: Section) -> list[str]:
    names = [name for name in table.names() if name != "rule"]
    if not names:
        table.problems.add(f"{table.path} needs at least one split besides rule")
    for name in names:
        if not SPLIT_NAME.fullmatch(name):
            table.problems.add(f"{table.path}.{name} is not a valid split name")
    return names


def _run_splits(root: Section) -> tuple[str, tuple[RunSplit, ...]]:
    table = root.table("splits")
    rule = table.text("rule", limit=LONG_TEXT)
    splits = [
        RunSplit(name, _identifiers(table.table(name), "runs")) for name in _split_names(table)
    ]
    return rule, tuple(splits)


def _traces(root: Section, common: Common) -> TraceCard:
    rule, splits = _run_splits(root)
    return TraceCard(
        common=common,
        recording=_recording(root, common.source),
        hosts=_hosts(root),
        faults=_faults(root),
        runs=_identifiers(root, "runs"),
        run_count=root.integer("run_count"),
        fault_free_runs=_identifiers(root, "fault_free_runs", allow_empty=True),
        split_rule=rule,
        splits=splits,
    )


def _generators(root: Section) -> tuple[Generator, ...]:
    found: list[Generator] = []
    for table in root.tables("generator"):
        found.append(
            Generator(
                model=table.text("model", limit=256),
                provider=table.text("provider", limit=128),
                terms=table.choice("terms", TERMS),
                license=_license(table, "license"),
                terms_note=table.text("terms_note", limit=LONG_TEXT),
                trajectories=table.integer("trajectories"),
            )
        )
    if not found:
        root.problems.add("generator needs at least one entry")
    return tuple(found)


def _repositories(root: Section) -> tuple[RepositoryEntry, ...]:
    return tuple(
        RepositoryEntry(
            id=_identifier(table, "id"),
            license=_license(table, "license"),
            trajectories=table.integer("trajectories"),
        )
        for table in root.tables("repository", required=False)
    )


def _incidents(root: Section) -> tuple[IncidentEntry, ...]:
    return tuple(
        IncidentEntry(id=_identifier(table, "id"), source=table.choice("source", INCIDENT_SOURCES))
        for table in root.tables("incident", required=False)
    )


def _gates(root: Section) -> GatesApplied:
    table = root.table("gates")
    references = table.optional_strings("contamination_references", items=200, length=2_048)
    return GatesApplied(
        terms=table.flag("terms"),
        license=table.flag("license"),
        poisoning=table.flag("poisoning"),
        privacy=table.flag("privacy"),
        contamination=table.flag("contamination"),
        allow_restricted_terms=table.optional_flag("allow_restricted_terms", False),
        contamination_references=references or (),
    )


def _redaction(root: Section) -> RedactionSummary:
    table = root.table("redaction")
    reviewed = table.flag("reviewed")
    replacements = table.counts("replacements", PRIVACY_KINDS)
    missing = [kind for kind in PRIVACY_KINDS if kind not in replacements]
    if table.has("replacements") and missing:
        table.problems.add(
            f"{table.name('replacements')} must give a count, which can be 0, "
            f"for: {', '.join(missing)}"
        )
    return RedactionSummary(reviewed=reviewed, replacements=replacements)


def _group_splits(root: Section) -> tuple[str, tuple[GroupSplit, ...]]:
    table = root.table("splits")
    rule = table.text("rule", limit=LONG_TEXT)
    splits: list[GroupSplit] = []
    for name in _split_names(table):
        part = table.table(name)
        splits.append(
            GroupSplit(
                name=name,
                repositories=_identifiers(part, "repositories", allow_empty=True),
                incidents=_identifiers(part, "incidents", allow_empty=True),
                trajectories=part.integer("trajectories"),
            )
        )
    return rule, tuple(splits)


def _trajectories(root: Section, common: Common) -> TrajectoryCard:
    rule, splits = _group_splits(root)
    return TrajectoryCard(
        common=common,
        purpose=root.choice("purpose", PURPOSES),
        trajectories=root.integer("trajectories"),
        generators=_generators(root),
        repositories=_repositories(root),
        incidents=_incidents(root),
        gates=_gates(root),
        redaction=_redaction(root),
        split_rule=rule,
        splits=splits,
    )


def parse_document(document: Mapping[str, Any]) -> tuple[Card | None, list[str]]:
    problems = Problems()
    root = Section(document, "", problems)
    schema = root.integer("schema")
    kind = root.choice("kind", CARD_KINDS)
    source = root.choice("source", CARD_SOURCES)
    card: Card | None = None
    if schema != CARD_SCHEMA and "schema" in document:
        problems.add(f"schema is {schema}, and this validator reads schema {CARD_SCHEMA}")
    elif kind:
        common = _common(root, source)
        card = _traces(root, common) if kind == "traces" else _trajectories(root, common)
        root.finish()
    structural = not problems
    if card is not None and structural:
        problems.items.extend(
            check_traces(card) if isinstance(card, TraceCard) else check_trajectories(card)
        )
    problems.items.extend(scan_document(document))
    return (card if structural else None), problems.items


def read_document(path: Path) -> Mapping[str, Any]:
    try:
        with path.open("rb") as handle:
            data = handle.read(MAXIMUM_CARD_BYTES + 1)
    except OSError as error:
        raise UnreadableCardError(f"{path} cannot be read: {error.strerror or error}") from error
    if len(data) > MAXIMUM_CARD_BYTES:
        raise UnreadableCardError(f"{path} is larger than {MAXIMUM_CARD_BYTES} bytes")
    try:
        return tomllib.loads(data.decode("utf-8"))
    except UnicodeDecodeError as error:
        raise UnreadableCardError(f"{path} is not UTF-8 text") from error
    except tomllib.TOMLDecodeError as error:
        raise UnreadableCardError(f"{path} is not valid TOML: {error}") from error
    except RecursionError as error:
        raise UnreadableCardError(f"{path} nests too deeply") from error
