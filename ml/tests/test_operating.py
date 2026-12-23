import unittest
from array import array

from sysora_ml.evaluation import Fault
from sysora_ml.evaluation.metrics import RunScore, score_run
from sysora_ml.evaluation.operating import (
    Point,
    RunInput,
    at_recall,
    best_point,
    build_curve,
    candidate_thresholds,
    single_point,
)
from sysora_ml.evaluation.scores import Channel, Gating, Identity, ScoreTable, Source
from tracekit import START

SECOND = 1_000
LENGTH = 1_000


def fault(identifier: str, onset: int, end: int, domain: str = "memory") -> Fault:
    return Fault(
        identifier,
        "mechanism",
        START + onset * SECOND,
        START + end * SECOND,
        10 * SECOND,
        30 * SECOND,
        frozenset({domain}),
        (),
    )


def channel(metric: str, bursts: dict[int, float], domain: str = "memory") -> Channel:
    scores = array("d", [0.0] * LENGTH)
    for second, score in bursts.items():
        for offset in range(5):
            scores[second + offset] = score
    times = array("q", [START + index * SECOND for index in range(LENGTH)])
    return Channel(Source(metric, (), domain), times, scores)


def table(*channels: Channel) -> ScoreTable:
    return ScoreTable(Identity("baseline", "test.rule"), Gating(6.0, 3, 3), channels, 3, 3, LENGTH)


FAULTS = (fault("one", 200, 260), fault("two", 600, 660))


def staircase() -> RunInput:
    detector = table(
        channel("mem.a", {205: 9.0}),
        channel("mem.b", {605: 5.0, 850: 5.0}),
        channel("mem.c", {400: 4.0}),
    )
    return RunInput(detector, (START, START + (LENGTH - 1) * SECOND), FAULTS)


class CurveTests(unittest.TestCase):
    def setUp(self) -> None:
        self.input = staircase()
        self.curve = build_curve([self.input], candidate_thresholds([self.input]))

    def points(self) -> list[tuple[float, float | None, float | None]]:
        return [
            (point.threshold, point.recall, point.false_alarms_per_day)
            for point in self.curve.points([0])
        ]

    def test_the_curve_has_a_threshold_between_every_pair_of_levels(self) -> None:
        thresholds = candidate_thresholds([self.input])
        for expected in (2.0, 4.5, 7.0, 9.09, 6.0):
            self.assertTrue(any(abs(value - expected) < 0.01 for value in thresholds), expected)
        self.assertEqual(list(thresholds), sorted(thresholds))

    def test_a_lower_threshold_finds_more_faults_and_more_false_alarms(self) -> None:
        by_threshold = {round(t, 2): (r, fa) for t, r, fa in self.points()}
        self.assertEqual(by_threshold[7.0][0], 0.5)
        self.assertEqual(by_threshold[7.0][1], 0.0)
        self.assertEqual(by_threshold[4.5][0], 1.0)
        self.assertGreater(by_threshold[4.5][1] or 0.0, 0.0)
        self.assertGreater(by_threshold[2.0][1] or 0.0, by_threshold[4.5][1] or 0.0)
        self.assertEqual(by_threshold[9.09][0], 0.0)

    def test_the_false_alarms_at_a_recall_are_the_lowest_that_reach_it(self) -> None:
        half = at_recall(self.curve, 0.5)
        self.assertTrue(half.reached)
        self.assertEqual(half.false_alarms_per_day.value, 0.0)
        self.assertEqual(half.recall, 0.5)
        full = at_recall(self.curve, 1.0)
        self.assertTrue(full.reached)
        self.assertEqual(full.recall, 1.0)
        self.assertGreater(full.false_alarms_per_day.value or 0.0, 0.0)
        self.assertLess(full.threshold or 99.0, 5.0)

    def test_a_recall_that_no_threshold_gives_is_a_state_and_not_a_number(self) -> None:
        silent = RunInput(
            table(channel("mem.a", {205: 9.0})),
            (START, START + (LENGTH - 1) * SECOND),
            FAULTS,
        )
        curve = build_curve([silent], candidate_thresholds([silent]))
        result = at_recall(curve, 0.9)
        self.assertFalse(result.reached)
        self.assertIsNone(result.false_alarms_per_day.value)
        self.assertEqual(result.best_recall, 0.5)
        self.assertIn("not reachable", result.reason or "")
        self.assertIn("0.500", result.reason or "")

    def test_an_interval_needs_five_runs(self) -> None:
        few = build_curve([self.input] * 3, candidate_thresholds([self.input]))
        estimate = at_recall(few, 0.5).false_alarms_per_day
        self.assertIsNone(estimate.interval)
        self.assertIn("at least 5 runs", estimate.reason or "")
        enough = build_curve([self.input] * 6, candidate_thresholds([self.input]))
        interval = at_recall(enough, 1.0).false_alarms_per_day.interval
        self.assertIsNotNone(interval)
        assert interval is not None
        self.assertLessEqual(interval.low, interval.high)

    def test_the_same_seed_gives_the_same_interval(self) -> None:
        curve = build_curve([self.input] * 6, candidate_thresholds([self.input]))
        self.assertEqual(at_recall(curve, 1.0, seed=3), at_recall(curve, 1.0, seed=3))

    def test_a_target_outside_the_range_is_refused(self) -> None:
        for bad in (0.0, 1.5):
            with self.assertRaises(ValueError):
                at_recall(self.curve, bad)

    def test_a_run_whose_faults_fill_the_trace_leaves_false_alarms_undefined(self) -> None:
        covering = (fault("all", -100, LENGTH + 100),)
        full = RunInput(
            table(channel("mem.a", {205: 9.0})), (START, START + (LENGTH - 1) * SECOND), covering
        )
        curve = build_curve([full], candidate_thresholds([full]))
        result = at_recall(curve, 0.5)
        self.assertFalse(result.reached)
        self.assertIn("fault-free time", result.reason or "")


class SelectionTests(unittest.TestCase):
    def test_ties_go_to_the_higher_recall_and_then_the_higher_threshold(self) -> None:
        points = [Point(2.0, 0.9, 1.0), Point(3.0, 0.8, 1.0), Point(4.0, 0.8, 1.0)]
        self.assertEqual(best_point(points, 0.8), Point(2.0, 0.9, 1.0))
        points = [Point(3.0, 0.8, 1.0), Point(4.0, 0.8, 1.0)]
        self.assertEqual(best_point(points, 0.8), Point(4.0, 0.8, 1.0))

    def test_points_without_a_defined_recall_or_rate_are_skipped(self) -> None:
        self.assertIsNone(best_point([Point(1.0, None, 0.0), Point(2.0, 1.0, None)], 0.5))

    def test_the_thresholds_are_thinned_but_keep_the_declared_one(self) -> None:
        many = [
            RunInput(
                table(*[channel(f"mem.{index}", {10 * index: 1.0 + index}) for index in range(40)]),
                (START, START + (LENGTH - 1) * SECOND),
                (),
            )
        ]
        thresholds = candidate_thresholds(many, limit=8)
        self.assertLessEqual(len(thresholds), 9)
        self.assertIn(6.0, thresholds)

    def test_one_operating_point_is_labeled(self) -> None:
        run: RunScore = score_run((START, START + (LENGTH - 1) * SECOND), FAULTS, [], ())
        point = single_point([run])
        self.assertEqual((point.recall, point.false_alarms_per_day), (0.0, 0.0))
        self.assertIn("one operating point", point.label)
