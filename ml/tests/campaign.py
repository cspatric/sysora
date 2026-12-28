import json
import random
from pathlib import Path

from sysora_ml.evaluation.trace_writer import write_trace
from tracekit import START, build, counter, gauge

SECOND = 1_000
TICKS = 240
ONSET = 150
END = 190
SHA = "a" * 64
CONFIG_SHA = "b" * 64
VERSION = "0.1.0-test"

MECHANISMS = {
    "memory_growth": ("memory", "mem.used_percent"),
    "cpu_saturation": ("cpu", "cpu.usage_percent"),
}


def manifest_text(
    name: str,
    *,
    status: str,
    kind: str,
    mechanism: str,
    reliable: bool,
    version: str,
    sha: str,
    config_sha: str,
    scenario: str,
    seed: int,
) -> str:
    reasons = "[]" if reliable else '["the load average was above the limit"]'
    return f"""schema = 1
name = "{name}"
status = "{status}"
campaign = "unit"
scenario = "{scenario}"
kind = "{kind}"
faults = ["{mechanism.replace("_", "-")}"]
mechanisms = ["{mechanism}"]
split = "train"
interval_seconds = 1
seed = {seed}
started_at = {START}
finished_at = {START + TICKS * SECOND}

[agent]
version = "{version}"
sha256 = "{sha}"
config_sha256 = "{config_sha}"
namespaces = ["user", "mount"]

[host]
environment = "unit-host"
kernel = "7.0.0"
cpus = 8
memory_mib = 16000
load_start = 1.0
load_end = 1.5
reliable = {str(reliable).lower()}
unreliable_reasons = {reasons}

[cost]
duration_seconds = 240.0
cpu_seconds = {1.0 + seed % 3 * 0.1}
peak_rss_kib = {6000 + seed * 10}
threads = 10
voluntary_context_switches = 4000
written_bytes = {200000 + seed}
"""


def timeline_text(mechanism: str, domain: str) -> str:
    identifier = mechanism.replace("_", "-")
    return f"""schema = 1

[tolerance]
before_seconds = 10
after_seconds = 30

[[fault]]
id = "{identifier}"
mechanism = "{mechanism}"
onset = {START + ONSET * SECOND}
end = {START + END * SECOND}
domains = ["{domain}"]
entities = ["workload"]

[run]
agent_namespaces = ["user", "mount"]
"""


def finding(second: int, phase: str, domain: str, metric: str) -> str:
    return json.dumps(
        {
            "record": "finding",
            "schema": 2,
            "phase": phase,
            "at": START + second * SECOND,
            "observer": "threshold",
            "rule": "unit.rule",
            "domain": domain,
            "severity": "warning",
            "metric": metric,
            "labels": {},
        }
    )


def alerts_text(kind: str, mechanism: str, seed: int) -> str:
    domain, metric = MECHANISMS[mechanism]
    lines = []
    if kind == "fault":
        lines += [
            finding(ONSET + 4, "raised", domain, metric),
            finding(END + 5, "cleared", domain, metric),
        ]
    else:
        lines += [
            finding(100, "raised", domain, metric),
            finding(110, "cleared", domain, metric),
            finding(180, "raised", domain, metric),
            finding(190, "cleared", domain, metric),
        ]
    if seed % 3 == 0:
        lines += [
            finding(20, "raised", "storage", "fs.used_percent"),
            finding(30, "cleared", "storage", "fs.used_percent"),
        ]
    return "\n".join(lines) + "\n"


def write_run(
    root: Path,
    name: str,
    *,
    seed: int,
    kind: str = "fault",
    mechanism: str = "memory_growth",
    status: str = "complete",
    reliable: bool = True,
    version: str = VERSION,
    sha: str = SHA,
    config_sha: str = CONFIG_SHA,
    manifest: bool = True,
    alerts: bool = True,
    scenario: str | None = None,
    visible: bool = True,
    domain: str | None = None,
) -> Path:
    generator = random.Random(seed)
    own_domain, metric = MECHANISMS[mechanism]
    domain = domain or own_domain
    memory = [generator.gauss(40.0, 0.3) for _ in range(TICKS)]
    cpu = [generator.gauss(20.0, 0.5) for _ in range(TICKS)]
    if kind == "fault" and visible:
        target = memory if metric == "mem.used_percent" else cpu
        for index in range(ONSET, END):
            target[index] += 30.0 if target is memory else 50.0
    received = 0.0
    columns = []
    for _ in range(TICKS):
        received += generator.gauss(1_000.0, 20.0)
        columns.append(received)
    trace = build(
        {
            gauge("mem.used_percent", 0): memory,
            gauge("cpu.usage_percent", 1): cpu,
            counter("net.rx_bytes", 2): columns,
            gauge("agent.cpu_percent", 3): [generator.gauss(0.5, 0.05) for _ in range(TICKS)],
            gauge("agent.memory_rss_bytes", 4, "bytes"): [
                8_000_000.0 + index for index in range(TICKS)
            ],
            gauge("agent.threads", 5, "count"): [10.0] * TICKS,
        }
    )
    directory = root / name
    directory.mkdir(parents=True)
    write_trace(trace, directory / "trace.jsonl")
    (directory / "timeline.toml").write_text(
        timeline_text(mechanism, domain)
        if kind == "fault"
        else timeline_text(mechanism, domain).split("[[fault]]")[0]
        + '[run]\nagent_namespaces = ["user", "mount"]\n',
        encoding="utf-8",
    )
    (directory / "sysora.toml").write_text("[agent]\n", encoding="utf-8")
    if alerts:
        (directory / "alerts.jsonl").write_text(
            alerts_text(kind, mechanism, seed), encoding="utf-8"
        )
    if manifest:
        (directory / "run.toml").write_text(
            manifest_text(
                name,
                status=status,
                kind=kind,
                mechanism=mechanism,
                reliable=reliable,
                version=version,
                sha=sha,
                config_sha=config_sha,
                scenario=scenario or mechanism.replace("_", "-"),
                seed=seed,
            ),
            encoding="utf-8",
        )
    return directory


def write_campaign(root: Path, per_class: int = 5) -> Path:
    campaign = root / "campaign"
    campaign.mkdir(parents=True)
    seed = 0
    for mechanism in MECHANISMS:
        for index in range(per_class):
            seed += 1
            write_run(
                campaign,
                f"{mechanism.replace('_', '-')}-{index + 1}",
                seed=seed,
                mechanism=mechanism,
            )
    for index in range(per_class):
        seed += 1
        write_run(campaign, f"quiet-{index + 1}", seed=seed, kind="fault-free", scenario="quiet")
    return campaign


SUPPORT = {
    "schema": 1,
    "environment": "unit-host",
    "host": {"kernel": "7.0.0", "cpus": 8, "memory_mib": 16000},
    "faults": [
        {"id": "memory-growth", "mechanism": "memory_growth", "supported": True, "reason": None},
        {
            "id": "io-limit",
            "mechanism": "io_limit",
            "supported": False,
            "reason": "the io controller is not delegated to the user manager",
        },
    ],
}


def overhead_document(version: str = VERSION, sha: str = SHA) -> dict[str, object]:
    return {
        "schema": 1,
        "agent": {"version": version, "sha256": sha},
        "interval_seconds": 1,
        "seconds": 30,
        "pairs": 10,
        "seed": 1,
        "host": {"cpus": 8, "memory_mib": 16000, "load_start": 1.0, "load_end": 1.4},
        "scenarios": [
            {
                "name": "idle",
                "runs": [],
                "summary": {
                    "pairs": 10,
                    "reliable_pairs": 9,
                    "agent_cpu_percent": {"mean": 0.35, "low": 0.3, "high": 0.4},
                    "agent_rss_kib": {"mean": 6300.0, "low": 6200.0, "high": 6400.0},
                    "p95_latency_change_percent": {"mean": None, "low": None, "high": None},
                },
            }
        ],
    }
