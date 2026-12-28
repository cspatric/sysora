from .alerts import Alert
from .timeline import Timeline
from .trace import Trace

OBSERVER = "oracle"
RULE = "oracle.timeline"
SEVERITY = "warning"
FALLBACK_DOMAIN = "other"


def oracle_alerts(trace: Trace, timeline: Timeline) -> tuple[Alert, ...]:
    alerts: list[Alert] = []
    for fault in timeline.faults:
        at = max(fault.onset, trace.start)
        if at > trace.end or at > fault.window_end:
            continue
        for domain in sorted(fault.domains) or [FALLBACK_DOMAIN]:
            alerts.append(
                Alert(
                    at=at,
                    observer=OBSERVER,
                    rule=RULE,
                    domain=domain,
                    severity=SEVERITY,
                    metric=f"oracle.{fault.id}",
                    labels=(("mechanism", fault.mechanism),) if fault.mechanism else (),
                )
            )
    return tuple(sorted(alerts, key=lambda alert: alert.at))
