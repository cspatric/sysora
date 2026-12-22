import json
import stat
import sys
from pathlib import Path

FINDING = {
    "record": "finding",
    "schema": 2,
    "phase": "raised",
    "observer": "threshold",
    "rule": "unit.rule",
    "domain": "memory",
    "severity": "warning",
    "metric": "mem.used_percent",
    "labels": {},
}


def finding(at: int, domain: str = "memory") -> str:
    return json.dumps({**FINDING, "at": at, "domain": domain})


def write_agent(
    path: Path,
    *,
    lines: list[str] | None = None,
    status: int = 0,
    stderr: str = "",
    log: Path | None = None,
    sleep: float = 0.0,
) -> Path:
    body = "\n".join(lines or [])
    source = f"""#!{sys.executable}
import json
import sys
import time

if {str(log) if log else None!r}:
    with open({str(log) if log else None!r}, "a", encoding="utf-8") as handle:
        handle.write(json.dumps(sys.argv[1:]) + "\\n")
if {sleep!r}:
    time.sleep({sleep!r})
sys.stderr.write({stderr!r})
sys.stdout.write({body!r})
sys.exit({status!r})
"""
    path.write_text(source, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR)
    return path
