from collections.abc import Mapping, Sequence
from pathlib import Path

from ..evaluation.metrics import percentile
from ..evaluation.summary import estimate_items, mean_of
from .cells import Document, estimate_json, unavailable
from .inputs import read_overhead
from .load import VITALS, Evidence, Loaded
from .options import Options
from .runs import RunDir

P95 = 0.95
NO_COST = "no run.toml of these runs carries a [cost] table"


def _mean(values: Sequence[float], options: Options, missing: str) -> Document:
    if not values:
        return unavailable(missing)
    return estimate_json(
        estimate_items(
            values, mean_of, resamples=options.resamples, seed=options.seed, missing=missing
        )
    )


def run_cost_section(loaded: Sequence[Loaded], options: Options) -> list[Document]:
    groups: dict[str, list[Loaded]] = {}
    for item in loaded:
        groups.setdefault(item.run.manifest.scenario or "unspecified", []).append(item)
    rows = []
    for scenario, items in sorted(groups.items()):
        cpu: list[float] = []
        rss: list[float] = []
        written: list[float] = []
        threads: list[float] = []
        for item in items:
            cost = item.run.manifest.cost
            seconds = cost.duration_seconds
            if cost.cpu_seconds is not None and seconds:
                cpu.append(cost.cpu_seconds / seconds * 100)
            if cost.written_bytes is not None and seconds:
                written.append(cost.written_bytes / seconds)
            if cost.peak_rss_kib is not None:
                rss.append(cost.peak_rss_kib)
            if cost.threads is not None:
                threads.append(cost.threads)
        rows.append(
            {
                "scenario": scenario,
                "runs": len(items),
                "cpu_percent": _mean(cpu, options, NO_COST),
                "peak_rss_kib": _mean(rss, options, NO_COST),
                "peak_rss_kib_max": max(rss) if rss else None,
                "threads_max": max(threads) if threads else None,
                "written_bytes_per_second": _mean(written, options, NO_COST),
            }
        )
    return rows


def vitals_section(loaded: Sequence[Loaded], options: Options) -> list[Document]:
    rows = []
    for metric in VITALS:
        means: list[float] = []
        tops: list[float] = []
        for item in loaded:
            values = item.vitals.get(metric)
            if values:
                means.append(sum(values) / len(values))
                tops.append(percentile(sorted(values), P95))
        rows.append(
            {
                "metric": metric,
                "runs": len(means),
                "mean": _mean(means, options, "no trace carries this series"),
                "p95_max": max(tops) if tops else None,
            }
        )
    return rows


def work_section(
    ids: Sequence[str],
    names: Mapping[str, str],
    loaded: Sequence[Loaded],
    evidence: Mapping[str, Mapping[str, Evidence]],
    options: Options,
) -> list[Document]:
    hours = sum(item.hours for item in loaded)
    rows = []
    for identifier in ids:
        items = list(evidence[identifier].values())
        tables = [item.table for item in items if item.table is not None]
        readings = sum(table.readings for table in tables)
        measured = [item.seconds for item in items if item.seconds is not None]
        note = None
        if identifier == "b0":
            note = "computed by the replay of the agent and not timed here"
        elif identifier == "b7":
            note = "reads the timeline and not the trace"
        rows.append(
            {
                "id": identifier,
                "name": names[identifier],
                "readings": readings if tables else None,
                "series_judged": sum(table.judged for table in tables) if tables else None,
                "readings_per_trace_hour": readings / hours if tables and hours > 0 else None,
                "seconds_per_trace_hour": (
                    sum(measured) / hours if options.timing and measured and hours > 0 else None
                ),
                "note": note,
            }
        )
    return rows


def _summary(value: object) -> Document:
    data = value if isinstance(value, dict) else {}
    return {key: data.get(key) for key in ("mean", "low", "high")}


def overhead_section(path: Path | None, runs: Sequence[RunDir]) -> Document:
    if path is None:
        return {"given": False, "reason": "no overhead.json was given, pass one with --overhead"}
    overhead = read_overhead(path)
    document = overhead.document
    scenarios = []
    for scenario in document["scenarios"]:
        summary = scenario.get("summary")
        data = summary if isinstance(summary, dict) else {}
        scenarios.append(
            {
                "name": scenario["name"],
                "pairs": data.get("pairs"),
                "reliable_pairs": data.get("reliable_pairs"),
                "agent_cpu_percent": _summary(data.get("agent_cpu_percent")),
                "agent_rss_kib": _summary(data.get("agent_rss_kib")),
                "p95_latency_change_percent": _summary(data.get("p95_latency_change_percent")),
            }
        )
    expected = {(run.manifest.agent.version, run.manifest.agent.sha256) for run in runs}
    note = None
    if (overhead.agent_version, overhead.agent_sha256) not in expected:
        note = (
            f"overhead.json was recorded with agent {overhead.agent_version} "
            f"({(overhead.agent_sha256 or '')[:12]}), which is not the agent of the runs"
        )
    return {
        "given": True,
        "agent_version": overhead.agent_version,
        "interval_seconds": document.get("interval_seconds"),
        "seconds": document.get("seconds"),
        "pairs": document.get("pairs"),
        "scenarios": scenarios,
        "note": note,
    }
