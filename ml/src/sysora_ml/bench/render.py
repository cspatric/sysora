import json
from collections.abc import Mapping, Sequence
from typing import Any

from .cells import Document, cell, plain

KIB_PER_MIB = 1024
BYTES_PER_MIB = 1_048_576
ALPHA_MARK = "reject"


def render_json(document: Document) -> str:
    return json.dumps(document, indent=2, sort_keys=True) + "\n"


def _table(headers: Sequence[str], rows: Sequence[Sequence[str]]) -> list[str]:
    lines = ["| " + " | ".join(headers) + " |", "|" + "|".join("---" for _ in headers) + "|"]
    lines.extend("| " + " | ".join(row) + " |" for row in rows)
    lines.append("")
    return lines


def _scaled(value: Mapping[str, Any], factor: float) -> Document:
    interval = value.get("interval")
    return {
        "value": None if value.get("value") is None else value["value"] * factor,
        "interval": None
        if not interval
        else {**interval, "low": interval["low"] * factor, "high": interval["high"] * factor},
        "reason": value.get("reason"),
    }


def _scope(document: Document) -> list[str]:
    scope = document["scope"]
    agent = scope["agent"]
    lines = [
        "## Scope",
        "",
        f"- Agent: version `{agent['version']}`, binary sha256 `{agent['sha256']}`, "
        f"configuration sha256 `{agent['config_sha256']}`. Every run below was recorded with it.",
        f"- {len(scope['runs'])} runs, {scope['faults']} faults, "
        f"{scope['trace_hours']:.3f} trace hours, of which {scope['fault_free_hours']:.3f} "
        "hours are outside every fault window and its tolerance.",
        f"- Hosts: {'; '.join(scope['hosts'])}.",
        f"- Seed {scope['seed']}. Intervals are bootstrap intervals over runs at "
        f"{round(scope['level'] * 100)}% with {scope['resamples']} resamples, and they need at "
        "least 5 runs. No point-adjusted score is used.",
        "",
    ]
    rows = [
        [
            f"`{run['name']}`",
            run["scenario"] or "-",
            run["kind"] or "-",
            run["split"] or "-",
            "-" if run["seed"] is None else str(run["seed"]),
            str(run["faults"]),
            f"{run['trace_hours']:.4f}",
            "-" if run["reliable"] is None else ("yes" if run["reliable"] else "no"),
        ]
        for run in scope["runs"]
    ]
    headers = ["Run", "Scenario", "Kind", "Split", "Seed", "Faults", "Trace hours", "Host reliable"]
    return lines + _table(headers, rows)


def _left_out(document: Document) -> list[str]:
    lines = ["## Runs left out", ""]
    ignored = document["ignored_runs"]
    if ignored:
        lines.append("Runs whose status is not `complete` are ignored:")
        lines.append("")
        lines.extend(f"- `{item['name']}`: {item['status']}" for item in ignored)
    else:
        lines.append("No run was ignored: every run is complete.")
    lines.append("")
    unreliable = document["unreliable_runs"]
    if unreliable["runs"]:
        action = "excluded" if unreliable["excluded"] else "included and flagged"
        lines.append(f"Runs on a host marked unreliable are {action}:")
        lines.append("")
        for item in unreliable["runs"]:
            reasons = "; ".join(item["reasons"]) or "no reason given"
            lines.append(f"- `{item['name']}`: {reasons}")
    else:
        lines.append("No run was recorded on a host marked unreliable.")
    lines.append("")
    return lines


def _detection(document: Document) -> list[str]:
    headers = [
        "Detector",
        "Runs",
        "Faults detected",
        "Recall",
        "Precision",
        "False alarms per day",
        "Median delay",
        "Opens per fault-free hour",
        "Re-openings per fault-free hour",
    ]
    rows = [
        [
            row["name"],
            str(row["runs"]),
            f"{row['detected']} of {row['faults']}",
            cell(row["recall"], 3),
            cell(row["precision"], 3),
            cell(row["false_alarms_per_day"], 2),
            cell(row["median_delay_seconds"], 1, " s"),
            cell(row["opens_per_hour"], 2),
            cell(row["reopens_per_hour"], 2),
        ]
        for row in document["detectors"]
    ]
    return [
        "## Detection, all runs pooled",
        "",
        "Event-level recall and precision with tolerance windows, the delay from onset to the "
        "first relevant alert, and false alarms per day of fault-free time. Flapping counts the "
        "findings that open, and open again after closing, in fault-free hours.",
        "",
        *_table(headers, rows),
    ]


def _mechanisms(document: Document) -> list[str]:
    lines = ["## Recall and delay by fault class", ""]
    if not document["mechanisms"]:
        return [*lines, "The timelines hold no fault.", ""]
    lines.append(
        "Per mechanism class of the timelines. False alarms belong to fault-free time and are "
        "in the tables above and below."
    )
    lines.append("")
    for section in document["mechanisms"]:
        lines.append(f"### {section['mechanism']}")
        lines.append("")
        rows = [
            [
                row["name"],
                str(row["runs"]),
                f"{row['detected']} of {row['faults']}",
                cell(row["recall"], 3),
                cell(row["median_delay_seconds"], 1, " s"),
            ]
            for row in section["rows"]
        ]
        lines.extend(
            _table(["Detector", "Runs", "Faults detected", "Recall", "Median delay"], rows)
        )
    return lines


def _fault_free(document: Document) -> list[str]:
    section = document["fault_free"]
    lines = ["## Fault-free runs", ""]
    if not section["runs"]:
        return [*lines, "No run is fault-free, so this table is empty.", ""]
    headers = [
        "Detector",
        "Runs",
        "Hours",
        "Alerts",
        "False alarms per day",
        "Opens per hour",
        "Re-openings per hour",
        "Closes",
    ]
    rows = [
        [
            row["name"],
            str(row["runs"]),
            f"{row['fault_free_hours']:.3f}",
            str(row["alerts"]),
            cell(row["false_alarms_per_day"], 2),
            cell(row["opens_per_hour"], 2),
            cell(row["reopens_per_hour"], 2),
            "-" if row["closes"] is None else str(row["closes"]),
        ]
        for row in section["rows"]
    ]
    return [*lines, *_table(headers, rows)]


def _operating_cell(point: Mapping[str, Any]) -> str:
    if not point["reached"]:
        return str(point["reason"])
    text = cell(point["false_alarms_per_day"], 2)
    where = (
        "the only operating point"
        if point["threshold"] is None
        else f"threshold {point['threshold']:.3g}"
    )
    return f"{text}, {where}, recall {point['recall']:.3f}"


def _operating(document: Document) -> list[str]:
    section = document["operating"]
    lines = [
        "## False alarms per day at a fixed recall",
        "",
        "The threshold of each detector is swept, and the table shows the fewest false alarms "
        "per day over the thresholds that reach the recall. Where none does, the cell says so.",
        "",
    ]
    targets = section["targets"]
    rows = []
    notes = []
    for row in section["rows"]:
        if row["kind"] == "none":
            cells = [row["label"]] + ["-"] * (len(targets) - 1)
        else:
            cells = [_operating_cell(point) for point in row["points"]]
        if row["kind"] == "single":
            notes.append(f"- {row['name']}: {row['label']}")
        rows.append([row["name"], *cells])
    table = _table(["Detector", *targets], rows)
    return [*lines, *table, *notes, *([""] if notes else [])]


def _comparisons(document: Document) -> list[str]:
    section = document["comparisons"]
    family = section["family"]
    lines = [
        "## Paired comparisons",
        "",
        f"Family `{family['name']}`: {family['size']} comparisons declared before the "
        f"evaluation, corrected together with Holm-Bonferroni at alpha {family['alpha']}. "
        f"Digest of the family: `sha256:{family['digest']}`.",
        "",
        "The difference is the first detector minus the second, paired by run, with a bootstrap "
        "interval. The p value is a sign-flip permutation test over runs: it needs at least 5 "
        "runs, is exact for up to 14 and seeded Monte Carlo beyond. A comparison that could not "
        "be made keeps its place in the family.",
        "",
    ]
    rows = []
    for item in section["outcomes"]:
        digits = 1 if item["metric"] == "median_delay" else 3
        if item["holm_adjusted"] is None:
            decision = f"not tested: {item['reason']}"
        else:
            decision = ALPHA_MARK if item["reject"] else "not significant"
        rows.append(
            [
                f"{item['first_name']} minus {item['second_name']}",
                item["metric"].replace("_", " "),
                cell(item["difference"], digits),
                "-" if item["p_value"] is None else f"{item['p_value']:.4f}",
                "-" if item["holm_adjusted"] is None else f"{item['holm_adjusted']:.4f}",
                decision,
            ]
        )
    headers = ["Comparison", "Metric", "Difference", "p", "Holm-adjusted p", "Decision"]
    return [*lines, *_table(headers, rows)]


def _cost(document: Document) -> list[str]:
    cost = document["cost"]
    lines = ["## Cost", "", "### The agent, from the manifest of each run", ""]
    rows = [
        [
            row["scenario"],
            str(row["runs"]),
            cell(row["cpu_percent"], 2),
            cell(_scaled(row["peak_rss_kib"], 1 / KIB_PER_MIB), 1),
            "-" if row["threads_max"] is None else f"{row['threads_max']:.0f}",
            cell(row["written_bytes_per_second"], 0),
        ]
        for row in cost["runs"]
    ]
    headers = [
        "Scenario",
        "Runs",
        "CPU, % of one core",
        "Peak resident memory, MiB",
        "Threads, highest",
        "Bytes written per second",
    ]
    lines.extend(_table(headers, rows))
    lines.extend(["### The agent, from its own series in the traces", ""])
    series_rows = []
    for row in cost["agent_series"]:
        scale = 1 / BYTES_PER_MIB if row["metric"].endswith("bytes") else 1.0
        unit = " MiB" if scale != 1.0 else ""
        mean = row["mean"] if scale == 1.0 else _scaled(row["mean"], scale)
        top = "-" if row["p95_max"] is None else f"{row['p95_max'] * scale:.3f}{unit}"
        series_rows.append([f"`{row['metric']}`", str(row["runs"]), cell(mean, 3, unit), top])
    lines.extend(_table(["Series", "Runs", "Mean over the runs", "Highest p95"], series_rows))
    lines.extend(["### The compute of the baselines", ""])
    work_rows = [
        [
            row["name"],
            "-" if row["readings"] is None else str(row["readings"]),
            "-" if row["series_judged"] is None else str(row["series_judged"]),
            plain(row["readings_per_trace_hour"], 0),
            plain(row["seconds_per_trace_hour"], 3),
            row["note"] or "",
        ]
        for row in cost["baselines"]
    ]
    headers = [
        "Detector",
        "Readings judged",
        "Series judged",
        "Readings per trace hour",
        "Seconds per trace hour",
        "Note",
    ]
    lines.extend(_table(headers, work_rows))
    if not cost["timing"]:
        lines.append(
            "Seconds per trace hour are not measured here: they change from run to run and would "
            "break the byte-for-byte reproducibility of this report. Pass `--timing` to measure "
            "them; the report then says it is not reproducible."
        )
        lines.append("")
    else:
        lines.append(
            "Seconds per trace hour were measured on this host with `--timing`; "
            "they are not reproducible."
        )
        lines.append("")
    lines.extend(_overhead(cost["overhead"]))
    return lines


def _span(value: Mapping[str, Any], digits: int) -> str:
    if value["mean"] is None:
        return "unavailable"
    low, high = value["low"], value["high"]
    return f"{value['mean']:.{digits}f} [{low:.{digits}f}, {high:.{digits}f}]"


def _overhead(section: Mapping[str, Any]) -> list[str]:
    lines = ["### Overhead of the agent, experiment E1", ""]
    if not section["given"]:
        return [*lines, f"Not reported: {section['reason']}.", ""]
    lines.append(
        f"From the overhead file: agent `{section['agent_version']}`, interval "
        f"{section['interval_seconds']} s, {section['seconds']} s per run, "
        f"{section['pairs']} pairs per scenario."
    )
    lines.append("")
    rows = []
    for item in section["scenarios"]:
        cpu, rss, latency = (
            item["agent_cpu_percent"],
            item["agent_rss_kib"],
            item["p95_latency_change_percent"],
        )

        rows.append(
            [
                item["name"],
                "-" if item["pairs"] is None else str(item["pairs"]),
                "-" if item["reliable_pairs"] is None else str(item["reliable_pairs"]),
                _span(cpu, 2),
                _span(rss, 0),
                _span(latency, 2),
            ]
        )
    headers = [
        "Scenario",
        "Pairs",
        "Reliable pairs",
        "Agent CPU, %",
        "Agent resident memory, KiB",
        "Change of p95 latency, %",
    ]
    lines.extend(_table(headers, rows))
    if section["note"]:
        lines.extend([section["note"] + ".", ""])
    return lines


def _robustness(document: Document) -> list[str]:
    section = document["robustness"]
    lines = ["## Robustness", ""]
    if not section["requested"]:
        return [*lines, f"Not run: {section['reason']}.", ""]
    lines.append(
        "The same detectors on perturbed copies of every trace: a collector unsupported, "
        "values missing at random, and a cut in the number of ticks. "
        f"{section['oracle'].capitalize()}."
    )
    if not section["b0"]["run"]:
        lines.append(f"{section['b0']['reason']}.")
    lines.append("")
    rows = []
    for condition in section["conditions"]:
        for row in condition["rows"]:
            rows.append(
                [
                    condition["name"],
                    row["name"],
                    cell(row["recall"], 3),
                    plain(row["recall_change"], 3),
                    cell(row["precision"], 3),
                    cell(row["false_alarms_per_day"], 2),
                    plain(row["false_alarms_change"], 2),
                ]
            )
    headers = [
        "Condition",
        "Detector",
        "Recall",
        "Change of recall",
        "Precision",
        "False alarms per day",
        "Change of false alarms",
    ]
    return [*lines, *_table(headers, rows)]


def _support(document: Document) -> list[str]:
    section = document["support"]
    lines = ["## Faults unsupported on this host", ""]
    if not section["given"]:
        return [*lines, f"{section['reason']}.", ""]
    lines.append(
        f"{section['supported']} of {section['total']} faults of the catalog run on this host "
        f"(environment {section['environment'] or '-'})."
    )
    lines.append("")
    if not section["unsupported"]:
        return [*lines, "None is unsupported.", ""]
    for item in section["unsupported"]:
        lines.append(
            f"- `{item['id']}` ({item['mechanism'] or 'no mechanism class'}): "
            f"{item['reason'] or 'no reason given'}"
        )
    return [*lines, ""]


def _not_run(document: Document) -> list[str]:
    lines = ["## Baselines not run", ""]
    if not document["not_run"]:
        return [*lines, "Every baseline of the catalog was run.", ""]
    lines.extend(
        f"- **{item['id'].upper()}**, {item['name']}: {item['text']}"
        for item in document["not_run"]
    )
    return [*lines, ""]


def _notes(document: Document) -> list[str]:
    if not document["notes"]:
        return []
    return ["## Notes", "", *[f"- {note}" for note in document["notes"]], ""]


def render_markdown(document: Document) -> str:
    lines = [
        "# Sysora benchmark report",
        "",
        "Generated from the run directories by `sysora-ml report`. The report holds no "
        "timestamp, so the same runs, options and seed give the same bytes.",
        "",
        *_scope(document),
        *_left_out(document),
        *_detection(document),
        *_mechanisms(document),
        *_fault_free(document),
        *_operating(document),
        *_comparisons(document),
        *_cost(document),
        *_robustness(document),
        *_support(document),
        *_not_run(document),
        *_notes(document),
    ]
    return "\n".join(lines).rstrip("\n") + "\n"
