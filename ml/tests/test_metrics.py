import unittest

from sysora_ml.evaluation import (
    Alert,
    Condition,
    EvaluationError,
    Fault,
    bootstrap,
    estimate,
    false_alarms_per_day,
    median_delay_seconds,
    paired_difference,
    precision,
    recall,
    score_run,
)
from sysora_ml.evaluation.metrics import MILLISECONDS_PER_DAY, RunScore, percentile

HOUR = 3_600_000


def fault(identifier: str, onset: int, end: int, domains: tuple[str, ...] = ()) -> Fault:
    return Fault(identifier, "", onset, end, 60_000, 120_000, frozenset(domains), ())


def alert(at: int, domain: str = "storage") -> Alert:
    return Alert(at, "o", "r", domain, "warning", "m", ())


class ScoreRunTests(unittest.TestCase):
    def test_a_detected_fault_has_a_delay_from_its_onset(self) -> None:
        score = score_run((0, 10 * HOUR), [fault("a", HOUR, 2 * HOUR)], [alert(HOUR + 90_000)])
        self.assertEqual((score.faults, score.detected), (1, 1))
        self.assertEqual(score.delays_ms, (90_000,))
        self.assertEqual((score.alerts, score.relevant, score.spurious), (1, 1, 0))

    def test_the_first_relevant_alert_decides_the_delay(self) -> None:
        alerts = [alert(HOUR + 200_000), alert(HOUR + 10_000), alert(HOUR + 500_000)]
        score = score_run((0, 10 * HOUR), [fault("a", HOUR, 2 * HOUR)], alerts)
        self.assertEqual(score.delays_ms, (10_000,))
        self.assertEqual(score.outcomes[0].alerts, 3)

    def test_an_alert_in_the_lead_tolerance_counts_with_a_negative_delay(self) -> None:
        score = score_run((0, 10 * HOUR), [fault("a", HOUR, 2 * HOUR)], [alert(HOUR - 30_000)])
        self.assertEqual(score.delays_ms, (-30_000,))

    def test_a_missed_fault_has_no_delay(self) -> None:
        score = score_run((0, 10 * HOUR), [fault("a", HOUR, 2 * HOUR)], [])
        self.assertEqual((score.faults, score.detected, score.delays_ms), (1, 0, ()))
        self.assertIsNone(score.outcomes[0].delay_ms)

    def test_alerts_outside_every_window_are_spurious(self) -> None:
        score = score_run((0, 10 * HOUR), [fault("a", HOUR, 2 * HOUR)], [alert(5 * HOUR)])
        self.assertEqual((score.relevant, score.spurious, score.unattributed), (0, 1, 0))

    def test_an_alert_of_another_domain_inside_a_window_is_unattributed(self) -> None:
        faults = [fault("a", HOUR, 2 * HOUR, ("storage",))]
        score = score_run((0, 10 * HOUR), faults, [alert(HOUR + 1, "memory")])
        self.assertEqual((score.relevant, score.spurious, score.unattributed), (0, 0, 1))
        self.assertEqual(score.detected, 0)

    def test_an_alert_may_detect_every_overlapping_fault_that_admits_it(self) -> None:
        faults = [fault("a", HOUR, 2 * HOUR), fault("b", HOUR + 600_000, 3 * HOUR)]
        score = score_run((0, 10 * HOUR), faults, [alert(HOUR + 900_000)])
        self.assertEqual(score.detected, 2)
        self.assertEqual(score.relevant, 1)

    def test_fault_free_time_excludes_the_union_of_the_windows(self) -> None:
        faults = [fault("a", HOUR, 2 * HOUR), fault("b", 2 * HOUR, 3 * HOUR)]
        score = score_run((0, 10 * HOUR), faults, [])
        windows = (3 * HOUR + 120_000) - (HOUR - 60_000)
        self.assertEqual(score.fault_free_ms, 10 * HOUR - windows)

    def test_a_window_is_clipped_to_the_span(self) -> None:
        score = score_run((0, 2 * HOUR), [fault("a", HOUR, 5 * HOUR)], [])
        self.assertEqual(score.fault_free_ms, HOUR - 60_000)

    def test_alerts_of_a_known_condition_are_ignored_and_counted_apart(self) -> None:
        known = Condition("full", frozenset({"storage"}), frozenset({"m"}), None, None)
        faults = [fault("a", HOUR, 2 * HOUR, ("storage",))]
        alerts = [alert(0), alert(HOUR + 1), alert(5 * HOUR)]
        score = score_run((0, 10 * HOUR), faults, alerts, [known])
        self.assertEqual((score.alerts, score.known, score.spurious, score.relevant), (0, 3, 0, 0))
        self.assertEqual(score.detected, 0)

    def test_a_condition_only_hides_what_it_names(self) -> None:
        known = Condition("full", frozenset({"storage"}), frozenset(), 1_000, 2_000)
        alerts = [alert(1_500), alert(3_000), alert(1_500, "memory")]
        score = score_run((0, 10 * HOUR), [], alerts, [known])
        self.assertEqual((score.known, score.spurious, score.alerts), (1, 2, 2))

    def test_a_fault_outside_the_span_takes_no_time_but_still_counts(self) -> None:
        score = score_run((0, HOUR), [fault("a", 9 * HOUR, 10 * HOUR)], [])
        self.assertEqual(score.fault_free_ms, HOUR)
        self.assertEqual(score.faults, 1)

    def test_an_alert_outside_the_span_means_the_inputs_do_not_belong_together(self) -> None:
        with self.assertRaises(EvaluationError):
            score_run((0, HOUR), [], [alert(2 * HOUR)])
        with self.assertRaises(EvaluationError):
            score_run((5, 1), [], [])


def run(
    faults: int = 0,
    detected: int = 0,
    alerts: int = 0,
    relevant: int = 0,
    spurious: int = 0,
    fault_free_ms: int = 0,
    delays_ms: tuple[int, ...] = (),
) -> RunScore:
    return RunScore(
        faults, detected, alerts, relevant, 0, spurious, 0, fault_free_ms, delays_ms, ()
    )


class StatisticTests(unittest.TestCase):
    def test_recall_precision_and_false_alarm_rate(self) -> None:
        runs = [
            run(
                faults=4,
                detected=3,
                alerts=6,
                relevant=4,
                spurious=2,
                fault_free_ms=MILLISECONDS_PER_DAY,
            ),
            run(
                faults=2,
                detected=1,
                alerts=2,
                relevant=1,
                spurious=1,
                fault_free_ms=MILLISECONDS_PER_DAY,
            ),
        ]
        self.assertAlmostEqual(recall(runs) or 0.0, 4 / 6)
        self.assertAlmostEqual(precision(runs) or 0.0, 5 / 8)
        self.assertAlmostEqual(false_alarms_per_day(runs) or 0.0, 1.5)

    def test_nothing_to_measure_is_none_and_never_zero(self) -> None:
        empty = [run()]
        self.assertIsNone(recall(empty))
        self.assertIsNone(precision(empty))
        self.assertIsNone(false_alarms_per_day(empty))
        self.assertIsNone(median_delay_seconds(empty))

    def test_the_median_delay_pools_every_fault(self) -> None:
        odd = [run(delays_ms=(1_000, 9_000)), run(delays_ms=(5_000,))]
        self.assertEqual(median_delay_seconds(odd), 5.0)
        even = [run(delays_ms=(1_000, 3_000, 5_000, 9_000))]
        self.assertEqual(median_delay_seconds(even), 4.0)

    def test_percentiles_interpolate(self) -> None:
        self.assertEqual(percentile([1.0, 2.0, 3.0, 4.0], 0.5), 2.5)
        self.assertEqual(percentile([7.0], 0.9), 7.0)
        with self.assertRaises(EvaluationError):
            percentile([], 0.5)


class BootstrapTests(unittest.TestCase):
    def runs(self, detected: list[int]) -> list[RunScore]:
        return [run(faults=1, detected=value, alerts=1, relevant=value) for value in detected]

    def test_fewer_than_five_runs_have_no_interval(self) -> None:
        self.assertIsNone(bootstrap(self.runs([1, 0, 1, 1]), recall))
        result = estimate(self.runs([1, 0, 1, 1]), recall)
        self.assertEqual(result.value, 0.75)
        self.assertIsNone(result.interval)
        self.assertIn("at least 5 runs", result.reason or "")

    def test_the_interval_is_deterministic_for_a_seed_and_brackets_the_estimate(self) -> None:
        runs = self.runs([1, 1, 1, 0, 1, 0, 1, 1])
        first = bootstrap(runs, recall, seed=3)
        second = bootstrap(runs, recall, seed=3)
        assert first is not None
        self.assertEqual(first, second)
        self.assertLessEqual(first.low, recall(runs) or 0.0)
        self.assertGreaterEqual(first.high, recall(runs) or 0.0)
        self.assertEqual(first.level, 0.95)

    def test_identical_runs_give_a_degenerate_interval(self) -> None:
        interval = bootstrap(self.runs([1] * 6), recall)
        assert interval is not None
        self.assertEqual((interval.low, interval.high), (1.0, 1.0))

    def test_an_estimate_with_nothing_to_measure_says_why(self) -> None:
        result = estimate([run()] * 6, recall)
        self.assertIsNone(result.value)
        self.assertIsNotNone(result.reason)

    def test_the_caller_names_why_there_is_nothing_to_measure(self) -> None:
        result = estimate([run()] * 6, recall, missing="the timelines have no faults")
        self.assertEqual(result.reason, "the timelines have no faults")

    def test_a_paired_difference_compares_the_same_runs(self) -> None:
        better = self.runs([1] * 6)
        worse = self.runs([0, 0, 1, 0, 0, 0])
        interval = paired_difference(better, worse, recall)
        assert interval is not None
        self.assertGreater(interval.low, 0.0)
        with self.assertRaises(EvaluationError):
            paired_difference(better, worse[:3], recall)
        self.assertIsNone(paired_difference(better[:3], worse[:3], recall))
