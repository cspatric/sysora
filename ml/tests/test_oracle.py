import unittest

from sysora_ml.evaluation import Fault, Timeline, score_run
from sysora_ml.evaluation.oracle import oracle_alerts
from tracekit import START, build, gauge, steady

SECOND = 1_000


def fault(
    identifier: str,
    onset: int,
    end: int,
    domains: tuple[str, ...],
    mechanism: str = "cpu_saturation",
) -> Fault:
    return Fault(
        id=identifier,
        mechanism=mechanism,
        onset=START + onset * SECOND,
        end=START + end * SECOND,
        before_ms=10 * SECOND,
        after_ms=30 * SECOND,
        domains=frozenset(domains),
        entities=(),
    )


class OracleTests(unittest.TestCase):
    def setUp(self) -> None:
        self.trace = build({gauge(): steady(300)})

    def score(self, faults: tuple[Fault, ...]) -> tuple[int, int, int, int]:
        timeline = Timeline(faults)
        alerts = oracle_alerts(self.trace, timeline)
        run = score_run((self.trace.start, self.trace.end), faults, alerts)
        return run.faults, run.detected, run.relevant, run.spurious

    def test_it_alerts_once_per_fault_domain_at_the_onset(self) -> None:
        faults = (fault("a", 100, 160, ("cpu", "memory")), fault("b", 200, 240, ("storage",)))
        alerts = oracle_alerts(self.trace, Timeline(faults))
        self.assertEqual(
            [(alert.at - START, alert.domain) for alert in alerts],
            [(100 * SECOND, "cpu"), (100 * SECOND, "memory"), (200 * SECOND, "storage")],
        )
        self.assertEqual(self.score(faults), (2, 2, 3, 0))

    def test_it_is_silent_without_faults(self) -> None:
        self.assertEqual(oracle_alerts(self.trace, Timeline(())), ())

    def test_it_has_no_delay_and_no_false_alarm(self) -> None:
        faults = (fault("a", 100, 160, ("cpu",)),)
        run = score_run(
            (self.trace.start, self.trace.end), faults, oracle_alerts(self.trace, Timeline(faults))
        )
        self.assertEqual(run.delays_ms, (0,))
        self.assertEqual(run.spurious + run.unattributed, 0)

    def test_a_fault_without_domains_is_attributed_to_other(self) -> None:
        (alert,) = oracle_alerts(self.trace, Timeline((fault("a", 50, 80, ()),)))
        self.assertEqual(alert.domain, "other")

    def test_a_fault_that_started_before_the_trace_is_alerted_at_its_first_tick(self) -> None:
        faults = (fault("a", -40, 20, ("cpu",)),)
        (alert,) = oracle_alerts(self.trace, Timeline(faults))
        self.assertEqual(alert.at, self.trace.start)

    def test_faults_outside_the_trace_cannot_be_alerted(self) -> None:
        faults = (fault("late", 900, 960, ("cpu",)), fault("early", -900, -800, ("cpu",)))
        self.assertEqual(oracle_alerts(self.trace, Timeline(faults)), ())
        self.assertEqual(self.score(faults)[1], 0)
