import argparse
import datetime
import json
import sys
from pathlib import Path

from ..provenance import DEFAULT_ALLOWED_TERMS, NEVER_TRAINABLE_TERMS, PERMISSIVE_LICENSES, TERMS
from .contamination import DEFAULT_NGRAM, DEFAULT_THRESHOLD, ReferenceFileError, build_index
from .gates import PURPOSES, GatePolicy, GateResult, apply_gates, rejection_counts
from .reader import Rejected, read_records, scan_file
from .record import DEFAULT_LIMITS, Limits, RecordError
from .redact import DEFAULT_MAX_SCAN, RedactionReport, redact_record
from .split import HELD_OUT, SPLIT_ORDER, SplitError, split_records
from .writer import write_records

USAGE_ERROR = 2
PROBLEMS = 1
SHOWN_PROBLEMS = 100
OPTIONAL_TERMS = tuple(term for term in TERMS if term not in NEVER_TRAINABLE_TERMS)


class CommandError(ValueError):
    pass


def _reading() -> argparse.ArgumentParser:
    parent = argparse.ArgumentParser(add_help=False)
    parent.add_argument("--max-line-bytes", type=int, default=DEFAULT_LIMITS.max_line_bytes)
    parent.add_argument("--max-events", type=int, default=DEFAULT_LIMITS.max_events)
    parent.add_argument("--max-field-length", type=int, default=DEFAULT_LIMITS.max_field_length)
    return parent


def register(parser: argparse.ArgumentParser) -> None:
    commands = parser.add_subparsers(dest="trajectories_command", required=True)
    validate = commands.add_parser(
        "validate", parents=[_reading()], help="check trajectory files against the schema"
    )
    validate.add_argument("files", type=Path, nargs="+", metavar="FILE")
    redact = commands.add_parser(
        "redact", parents=[_reading()], help="replace secrets and personal data in a file"
    )
    redact.add_argument("source", type=Path, metavar="IN")
    redact.add_argument("target", type=Path, metavar="OUT")
    redact.add_argument("--max-scan", type=int, default=DEFAULT_MAX_SCAN)
    gates = commands.add_parser(
        "gates", parents=[_reading()], help="keep the trajectories that may enter a dataset"
    )
    gates.add_argument("source", type=Path, metavar="IN")
    gates.add_argument("--purpose", choices=PURPOSES, required=True)
    gates.add_argument(
        "--out", type=Path, required=True, help="writes DIR/accepted.jsonl and DIR/rejected.json"
    )
    gates.add_argument("--allow-terms", action="append", default=[], choices=OPTIONAL_TERMS)
    gates.add_argument("--allow-license", action="append", default=[], metavar="SPDX_ID")
    gates.add_argument("--reference", action="append", type=Path, default=[], metavar="FILE")
    gates.add_argument("--ngram", type=int, default=DEFAULT_NGRAM)
    gates.add_argument("--overlap", type=float, default=DEFAULT_THRESHOLD)
    split = commands.add_parser(
        "split", parents=[_reading()], help="split by repository and by incident, without leaks"
    )
    split.add_argument("source", type=Path, metavar="IN")
    split.add_argument("--out", type=Path, required=True)
    split.add_argument("--seed", type=int, required=True)
    split.add_argument("--held-out-fraction", type=float, required=True)
    split.add_argument("--validation-fraction", type=float, default=0.0)
    split.add_argument(
        "--cutoff", help="a time with a zone: groups with a later trajectory are held out"
    )


def _limits(options: argparse.Namespace) -> Limits:
    try:
        return Limits(
            max_line_bytes=options.max_line_bytes,
            max_events=options.max_events,
            max_field_length=options.max_field_length,
        )
    except ValueError as error:
        raise CommandError(str(error)) from error


def _validate(options: argparse.Namespace) -> int:
    limits = _limits(options)
    failed = False
    for path in options.files:
        count = 0
        problems: list[str] = []
        for item in scan_file(path, limits):
            if isinstance(item, Rejected):
                problems.append(f"{path}:{item.error.line}: {item.error.reason}")
            else:
                count += 1
        for problem in problems[:SHOWN_PROBLEMS]:
            sys.stdout.write(f"{problem}\n")
        if len(problems) > SHOWN_PROBLEMS:
            sys.stdout.write(f"{path}: and {len(problems) - SHOWN_PROBLEMS} more problems\n")
        if problems:
            failed = True
        else:
            sys.stdout.write(f"{path}: {count} records, all valid\n")
    return PROBLEMS if failed else 0


def _redact(options: argparse.Namespace) -> int:
    if options.target.resolve() == options.source.resolve():
        raise CommandError("OUT must be a different file from IN")
    limits = _limits(options)
    report = RedactionReport()
    redacted = []
    for record in read_records(options.source, limits):
        clean, counts, truncated = redact_record(record, max_scan=options.max_scan, limits=limits)
        report.add(counts, truncated)
        redacted.append(clean)
    write_records(options.target, redacted)
    found = ", ".join(f"{kind} {count}" for kind, count in sorted(report.replacements.items()))
    sys.stdout.write(
        f"redacted {report.records} trajectories, {report.records_changed} changed, "
        f"{report.total} replacements ({found or 'none'}), {report.truncated_fields} fields cut\n"
    )
    sys.stdout.write(f"wrote {options.target}\n")
    return 0


def _policy(options: argparse.Namespace) -> GatePolicy:
    return GatePolicy(
        allowed_terms=DEFAULT_ALLOWED_TERMS | frozenset(options.allow_terms),
        allowed_licenses=PERMISSIVE_LICENSES | frozenset(options.allow_license),
    )


def _rejection_report(options: argparse.Namespace, result: GateResult) -> dict[str, object]:
    return {
        "purpose": options.purpose,
        "accepted": len(result.accepted),
        "rejected": len(result.rejected),
        "by_gate": rejection_counts(result.rejected),
        "records": [
            {
                "id": item.id,
                "reasons": [{"gate": r.gate, "reason": r.reason} for r in item.rejections],
            }
            for item in result.rejected
        ],
    }


def _gates(options: argparse.Namespace) -> int:
    limits = _limits(options)
    index = (
        build_index(options.reference, options.ngram, options.overlap)
        if options.reference
        else None
    )
    result = apply_gates(
        read_records(options.source, limits), options.purpose, _policy(options), index
    )
    options.out.mkdir(parents=True, exist_ok=True)
    write_records(options.out / "accepted.jsonl", result.accepted)
    report = _rejection_report(options, result)
    (options.out / "rejected.json").write_text(
        json.dumps(report, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    by_gate = ", ".join(
        f"{gate} {count}" for gate, count in sorted(rejection_counts(result.rejected).items())
    )
    sys.stdout.write(
        f"purpose {options.purpose}: {len(result.accepted)} accepted, "
        f"{len(result.rejected)} rejected ({by_gate or 'none'})\n"
    )
    sys.stdout.write(
        f"wrote {options.out / 'accepted.jsonl'} and {options.out / 'rejected.json'}\n"
    )
    return 0


def _cutoff(text: str | None) -> datetime.datetime | None:
    if text is None:
        return None
    try:
        moment = datetime.datetime.fromisoformat(text)
    except ValueError as error:
        raise CommandError(f"--cutoff is not an ISO 8601 time: {text!r}") from error
    if moment.tzinfo is None:
        raise CommandError("--cutoff needs a time zone, such as 2026-06-01T00:00:00Z")
    return moment


def _split(options: argparse.Namespace) -> int:
    limits = _limits(options)
    result = split_records(
        read_records(options.source, limits),
        seed=options.seed,
        held_out_fraction=options.held_out_fraction,
        validation_fraction=options.validation_fraction,
        cutoff=_cutoff(options.cutoff),
    )
    options.out.mkdir(parents=True, exist_ok=True)
    counts: dict[str, int] = {}
    for name in SPLIT_ORDER:
        records = result.splits[name]
        if records or name != "validation":
            write_records(options.out / f"{name}.jsonl", records)
        counts[name] = len(records)
    summary = {
        "seed": options.seed,
        "held_out_fraction": options.held_out_fraction,
        "validation_fraction": options.validation_fraction,
        "cutoff": options.cutoff,
        "counts": counts,
        "groups": {name: list(keys) for name, keys in result.groups.items()},
        "forced_into_held_out_by_cutoff": result.forced_by_cutoff,
        "leaks": [],
    }
    (options.out / "split.json").write_text(
        json.dumps(summary, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    shown = ", ".join(f"{name} {count}" for name, count in counts.items())
    sys.stdout.write(f"split {sum(counts.values())} trajectories: {shown}\n")
    sys.stdout.write(f"no repository or incident is in two splits; wrote {options.out}\n")
    if result.forced_by_cutoff:
        sys.stdout.write(
            f"{result.forced_by_cutoff} trajectories are in {HELD_OUT} because of the cutoff\n"
        )
    return 0


HANDLERS = {"validate": _validate, "redact": _redact, "gates": _gates, "split": _split}


def run(options: argparse.Namespace) -> int:
    try:
        return HANDLERS[options.trajectories_command](options)
    except (
        CommandError,
        RecordError,
        ReferenceFileError,
        SplitError,
        ValueError,
        OSError,
    ) as error:
        sys.stderr.write(f"error: {error}\n")
        return USAGE_ERROR
