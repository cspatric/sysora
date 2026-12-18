from collections.abc import Sequence

from .model import Card, Common, HostClass, TraceCard, TrajectoryCard

NONE_GIVEN = "none"


def _escape(text: str) -> str:
    return " ".join(text.split()).replace("|", "\\|")


def _table(header: Sequence[str], rows: Sequence[Sequence[str]]) -> list[str]:
    lines = [f"| {' | '.join(header)} |", f"|{'---|' * len(header)}"]
    lines.extend(f"| {' | '.join(_escape(cell) for cell in row)} |" for row in rows)
    return lines


def _names(items: Sequence[str]) -> str:
    return ", ".join(f"`{item}`" for item in items) if items else NONE_GIVEN


def _head(common: Common, kind: str) -> list[str]:
    lines = [
        f"# {common.name} {common.version}",
        "",
        common.description,
        "",
        *_table(
            ["Field", "Value"],
            [
                ["Kind", kind],
                ["Source", common.source],
                ["Created", common.created.isoformat()],
                ["License of the data", common.license],
            ],
        ),
    ]
    if common.synthetic is not None:
        lines += [
            "",
            "## Synthetic generation",
            "",
            f"{common.synthetic.generator} Seed: {common.synthetic.seed}.",
        ]
    return lines


def _tail(common: Common) -> list[str]:
    return [
        "",
        "## Privacy",
        "",
        common.privacy,
        "",
        "## Known gaps",
        "",
        *[f"- {gap}" for gap in common.known_gaps],
        "",
    ]


def _host(host: HostClass) -> list[str]:
    details = [
        text
        for text in (
            host.os,
            host.kernel,
            f"{host.cpu_cores} CPUs" if host.cpu_cores else None,
            f"{host.memory_mib} MiB" if host.memory_mib else None,
        )
        if text
    ]
    summary = f"{host.description} ({'; '.join(details)})" if details else host.description
    return [host.name, str(host.count), summary]


def _traces(card: TraceCard) -> list[str]:
    recording = card.recording
    period = (
        f"{recording.start.isoformat()} to {recording.end.isoformat()}"
        if recording.start and recording.end
        else "not recorded"
    )
    lines = _head(card.common, "traces")
    lines += [
        "",
        "## Recording",
        "",
        *_table(
            ["Field", "Value"],
            [
                ["Tool", f"{recording.tool} {recording.tool_version}"],
                ["Interval", f"{recording.interval_ms} ms"],
                ["Period", period],
            ],
        ),
    ]
    if card.hosts:
        lines += [
            "",
            "## Host classes",
            "",
            *_table(["Class", "Hosts", "Description"], [_host(h) for h in card.hosts]),
        ]
    faults = [
        [fault.mechanism, fault.domain, str(len(fault.runs)), fault.description or ""]
        for fault in card.faults
    ]
    lines += [
        "",
        "## Injected faults",
        "",
        *_table(["Mechanism", "Domain", "Runs", "Description"], faults),
        "",
        f"Runs without a fault: {len(card.fault_free_runs)}. Runs in total: {card.run_count}.",
        "",
        "## Splits",
        "",
        card.split_rule,
        "",
        *_table(
            ["Split", "Runs", "Names"],
            [[s.name, str(len(s.runs)), _names(s.runs)] for s in card.splits],
        ),
    ]
    return lines + _tail(card.common)


def _trajectories(card: TrajectoryCard) -> list[str]:
    lines = _head(card.common, "trajectories")
    lines += [
        "",
        f"Purpose: {card.purpose}. Trajectories: {card.trajectories}.",
        "",
        "## Generators",
        "",
        *_table(
            ["Model", "Provider", "Terms", "License", "Trajectories"],
            [
                [g.model, g.provider, g.terms, g.license, str(g.trajectories)]
                for g in card.generators
            ],
        ),
    ]
    for generator in card.generators:
        lines += ["", f"Terms of `{generator.model}`: {generator.terms_note}"]
    if card.repositories:
        lines += [
            "",
            "## Repositories",
            "",
            *_table(
                ["Repository", "License", "Trajectories"],
                [[r.id, r.license, str(r.trajectories)] for r in card.repositories],
            ),
        ]
    if card.incidents:
        lines += [
            "",
            "## Incidents",
            "",
            *_table(["Incident", "Source"], [[i.id, i.source] for i in card.incidents]),
        ]
    gates = card.gates
    applied = [
        ("terms", gates.terms),
        ("license", gates.license),
        ("poisoning", gates.poisoning),
        ("privacy", gates.privacy),
        ("contamination", gates.contamination),
    ]
    lines += [
        "",
        "## Gates applied",
        "",
        *_table(["Gate", "Applied"], [[name, "yes" if flag else "no"] for name, flag in applied]),
    ]
    if gates.contamination_references:
        lines += [
            "",
            "Lists checked against:",
            "",
            *[f"- {item}" for item in gates.contamination_references],
        ]
    replaced = [[kind, str(count)] for kind, count in sorted(card.redaction.replacements.items())]
    review = "reviewed by a person" if card.redaction.reviewed else "not reviewed by a person"
    lines += [
        "",
        "## Redaction",
        "",
        f"The export was {review}.",
        "",
        *_table(["Kind", "Replacements"], replaced),
    ]
    parts = [
        [s.name, str(s.trajectories), _names(s.repositories), _names(s.incidents)]
        for s in card.splits
    ]
    lines += [
        "",
        "## Splits",
        "",
        card.split_rule,
        "",
        *_table(["Split", "Trajectories", "Repositories", "Incidents"], parts),
    ]
    return lines + _tail(card.common)


def render_card(card: Card) -> str:
    lines = _traces(card) if isinstance(card, TraceCard) else _trajectories(card)
    return "\n".join(lines)
