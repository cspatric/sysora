from collections.abc import Mapping, Sequence
from pathlib import Path

from ..evaluation.detectors import (
    CATALOG,
    IMPLEMENTED,
    REGISTRY,
    Detector,
    unavailable,
)
from .cells import Document
from .costs import overhead_section, run_cost_section, vitals_section, work_section
from .errors import BenchError
from .inputs import read_support
from .load import (
    Evidence,
    Loaded,
    evidence_of_detector,
    evidence_of_events,
    load_run,
)
from .options import Options
from .robustness import robustness_section
from .runs import RunDir, discover, ensure_comparable
from .sections import (
    comparison_section,
    detection_section,
    mechanism_section,
    operating_section,
)

REPORT_SCHEMA = 1
NO_SUPPORT = (
    "no support.json was given, so the report cannot say which faults of the catalog "
    "are unsupported on this host"
)
SUPPORT_FILE = "support.json"


def _facts(evidence: Mapping[str, Evidence], key: str) -> int:
    return sum(item.table.facts.get(key, 0) for item in evidence.values() if item.table is not None)


def _notes(evidence: Mapping[str, Mapping[str, Evidence]]) -> list[str]:
    notes = []
    if "b2" in evidence:
        judged = _facts(evidence["b2"], "judged_series")
        seasonal = _facts(evidence["b2"], "seasonal_series")
        notes.append(
            f"B2 judged {judged} series over all runs and used a seasonal component on "
            f"{seasonal} of them. A series gets one only when two full periods of history exist "
            "for a candidate period and the period lowers the residual on the last period; "
            f"the other {judged - seasonal} used a robust trend (rolling median) with a MAD "
            "residual. The traces of a short Lab run are far shorter than the candidate "
            "periods, so there B2 is that robust trend."
        )
    if "b3" in evidence:
        notes.append(
            "B3 is fitted on the first 40% of the ticks of every run, assuming they are "
            "normal, and scores the windows after them; it keeps no state across runs and "
            f"uses no label. It scored {_facts(evidence['b3'], 'scored_windows')} windows "
            f"after fitting on {_facts(evidence['b3'], 'fit_windows')}."
        )
    return notes


def _complete(
    loaded: Sequence[Loaded], evidence: Mapping[str, Mapping[str, Evidence]]
) -> Mapping[str, Evidence]:
    for items in evidence.values():
        if len(items) == len(loaded):
            return items
    return next(iter(evidence.values()))


def _scope(
    loaded: Sequence[Loaded], evidence: Mapping[str, Mapping[str, Evidence]], options: Options
) -> Document:
    first = loaded[0].run.manifest.agent
    some = _complete(loaded, evidence)
    return {
        "agent": {
            "version": first.version,
            "sha256": first.sha256,
            "config_sha256": first.config_sha256,
        },
        "runs": [
            {
                "name": item.run.name,
                "scenario": item.run.manifest.scenario,
                "kind": item.run.manifest.kind,
                "split": item.run.manifest.split,
                "seed": item.run.manifest.seed,
                "faults": len(item.timeline.faults),
                "trace_hours": item.hours,
                "reliable": item.run.manifest.host.reliable,
            }
            for item in loaded
        ],
        "faults": sum(len(item.timeline.faults) for item in loaded),
        "trace_hours": sum(item.hours for item in loaded),
        "fault_free_hours": sum(entry.score.fault_free_days for entry in some.values()) * 24,
        "hosts": sorted(
            {
                f"{item.run.manifest.host.environment or '-'}, "
                f"kernel {item.run.manifest.host.kernel or '-'}, "
                f"{item.run.manifest.host.cpus or '-'} cpus, "
                f"{item.run.manifest.host.memory_mib or '-'} MiB"
                for item in loaded
            }
        ),
        "seed": options.seed,
        "resamples": options.resamples,
        "level": 0.95,
    }


def _support(root: Path, options: Options) -> Document:
    path = options.support
    if path is None and (root / SUPPORT_FILE).is_file():
        path = root / SUPPORT_FILE
    if path is None:
        return {"given": False, "reason": NO_SUPPORT}
    support = read_support(path)
    return {
        "given": True,
        "environment": support.environment,
        "total": len(support.faults),
        "supported": sum(1 for item in support.faults if item.supported),
        "unsupported": [
            {"id": item.id, "mechanism": item.mechanism, "reason": item.reason}
            for item in support.faults
            if not item.supported
        ],
    }


def _not_run(
    present: set[str], reasons: Mapping[str, str], names: Mapping[str, str]
) -> list[Document]:
    lines = []
    for info in CATALOG:
        if info.id in present:
            continue
        text = reasons.get(info.id) or info.detail
        lines.append(
            {
                "id": info.id,
                "name": names.get(info.id, info.name),
                "status": info.status if info.id not in reasons else "unavailable",
                "text": text if text.startswith("not run") else f"not run: {text}",
            }
        )
    return lines


def _evidence(
    loaded: Sequence[Loaded], detectors: Sequence[Detector], options: Options
) -> tuple[dict[str, dict[str, Evidence]], dict[str, str], list[Detector], list[str]]:
    evidence: dict[str, dict[str, Evidence]] = {}
    reasons: dict[str, str] = {}
    notes: list[str] = []
    ran: list[Detector] = []
    have = [item for item in loaded if item.events is not None]
    if have:
        evidence["b0"] = {
            item.run.name: evidence_of_events(item, item.events or ()) for item in have
        }
        if len(have) != len(loaded):
            missing = ", ".join(sorted(item.run.name for item in loaded if item.events is None))
            notes.append(
                f"B0 is scored only on the runs that have an alerts.jsonl; without: {missing}"
            )
    else:
        reasons["b0"] = "no run has an alerts.jsonl"
    for detector in detectors:
        reason = unavailable(detector.id)
        if reason is not None:
            reasons[detector.id] = reason
            continue
        ran.append(detector)
        evidence[detector.id] = {
            item.run.name: evidence_of_detector(item, detector, timing=options.timing)
            for item in loaded
        }
    return evidence, reasons, ran, notes


def analyze(root: Path, options: Options, detectors: Sequence[Detector] | None = None) -> Document:
    runs = discover(root)
    complete = [run for run in runs if run.manifest.complete]
    ignored = [run for run in runs if not run.manifest.complete]
    flagged = [run for run in complete if run.manifest.unreliable]
    chosen: list[RunDir] = [
        run for run in complete if not (options.exclude_unreliable and run.manifest.unreliable)
    ]
    if not chosen:
        raise BenchError("there is no complete run to report on")
    ensure_comparable(chosen)
    loaded = [load_run(run) for run in chosen]
    candidates = (
        list(detectors) if detectors is not None else [REGISTRY[key] for key in sorted(REGISTRY)]
    )
    evidence, reasons, ran, partial = _evidence(loaded, candidates, options)
    if not evidence:
        raise BenchError("no detector could be scored on these runs")
    names = {info.id: info.name for info in CATALOG} | {item.id: item.name for item in ran}
    ids = sorted(evidence)
    free = [item.run.name for item in loaded if not item.timeline.faults]
    return {
        "schema": REPORT_SCHEMA,
        "scope": _scope(loaded, evidence, options),
        "ignored_runs": [{"name": run.name, "status": run.manifest.status} for run in ignored],
        "unreliable_runs": {
            "excluded": options.exclude_unreliable,
            "runs": [
                {"name": run.name, "reasons": list(run.manifest.host.unreliable_reasons)}
                for run in flagged
            ],
        },
        "detectors": detection_section(ids, names, evidence, options),
        "mechanisms": mechanism_section(ids, names, loaded, evidence, options),
        "fault_free": {
            "runs": free,
            "rows": detection_section(ids, names, evidence, options, free) if free else [],
        },
        "operating": operating_section(ids, names, loaded, evidence, options),
        "comparisons": comparison_section(evidence, names, options),
        "cost": {
            "runs": run_cost_section(loaded, options),
            "agent_series": vitals_section(loaded, options),
            "baselines": work_section(ids, names, loaded, evidence, options),
            "timing": options.timing,
            "overhead": overhead_section(options.overhead, chosen),
        },
        "robustness": robustness_section(loaded, ran, names, evidence, options),
        "support": _support(root, options),
        "not_run": _not_run(set(evidence), reasons, names),
        "notes": _notes(evidence) + partial,
        "implemented": sorted(info.id for info in CATALOG if info.status == IMPLEMENTED),
    }
