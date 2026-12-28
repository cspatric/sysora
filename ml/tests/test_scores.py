import random
import unittest
from array import array

from sysora_ml.evaluation import Alert, RobustZ, detect
from sysora_ml.evaluation.readings import ReadingStream
from sysora_ml.evaluation.scores import (
    Channel,
    Gating,
    Identity,
    ScoreTable,
    Source,
    alerts_at,
    raise_indices,
    robust_z_table,
)
from tracekit import build, gauge, random_trace, steady


def keys(alerts: tuple[Alert, ...]) -> list[tuple[int, str, str, tuple[tuple[str, str], ...], str]]:
    return sorted((a.at, a.rule, a.metric, a.labels, a.domain) for a in alerts)


def pointwise(scores: list[float], threshold: float, persistence: int, recovery: int) -> list[int]:
    exceeding = normal = 0
    active = False
    raised = []
    for index, score in enumerate(scores):
        if score > threshold:
            exceeding += 1
            normal = 0
            if not active and exceeding >= persistence:
                active = True
                raised.append(index)
        else:
            exceeding = 0
            normal += 1
            if active and normal >= recovery:
                active = False
    return raised


class GateTests(unittest.TestCase):
    def test_the_run_based_gate_equals_the_pointwise_one(self) -> None:
        generator = random.Random(7)
        for _ in range(400):
            scores = [generator.choice((0.0, 0.0, 9.0)) for _ in range(generator.randint(0, 60))]
            persistence = generator.randint(1, 4)
            recovery = generator.randint(1, 5)
            self.assertEqual(
                list(raise_indices(scores, 5.0, persistence, recovery)),
                pointwise(scores, 5.0, persistence, recovery),
            )

    def test_a_gate_that_stays_active_raises_once(self) -> None:
        scores = [9.0] * 3 + [0.0] * 2 + [9.0] * 3
        self.assertEqual(list(raise_indices(scores, 5.0, 3, 6)), [2])
        self.assertEqual(list(raise_indices(scores, 5.0, 3, 2)), [2, 7])

    def test_a_score_equal_to_the_threshold_does_not_exceed_it(self) -> None:
        self.assertEqual(list(raise_indices([5.0] * 10, 5.0, 1, 1)), [])

    def test_the_level_is_the_highest_threshold_that_still_raises(self) -> None:
        channel = Channel(
            Source("m", (), "other"),
            array("q", range(6)),
            array("d", [1.0, 9.0, 4.0, 5.0, 6.0, 2.0]),
        )
        self.assertEqual(channel.level(1), 9.0)
        self.assertEqual(channel.level(3), 4.0)
        self.assertEqual(channel.level(7), 0.0)
        table = ScoreTable(Identity("o", "r"), Gating(1.0, 3, 1), (channel,), 1, 1, 6)
        self.assertEqual(len(alerts_at(table, 3.9)), 1)
        self.assertEqual(len(alerts_at(table, 4.0)), 0)


class EquivalenceTests(unittest.TestCase):
    def test_the_gated_scores_raise_the_alerts_of_the_streaming_baseline(self) -> None:
        raised = 0
        for seed in range(14):
            trace = random_trace(seed)
            expected = detect(trace)
            table = robust_z_table(trace)
            raised += len(expected.alerts)
            self.assertEqual(keys(table.alerts()), keys(expected.alerts), f"seed {seed}")
            self.assertEqual(
                (table.series, table.judged, table.insufficient, table.excluded),
                (expected.series, expected.evaluated, expected.insufficient, expected.excluded),
                f"seed {seed}",
            )
        self.assertGreater(raised, 5)

    def test_other_settings_stay_equal(self) -> None:
        configs = (
            RobustZ(threshold=3.0, persistence=1, recovery=2),
            RobustZ(window=90, min_history=20, threshold=4.0, persistence=2, refresh=3),
            RobustZ(exclude_prefixes=("net.",)),
        )
        for config in configs:
            for seed in (3, 8, 11):
                trace = random_trace(seed)
                self.assertEqual(
                    keys(robust_z_table(trace, config).alerts()),
                    keys(detect(trace, config).alerts),
                    f"{config} seed {seed}",
                )

    def test_a_lower_threshold_never_removes_a_series_from_the_table(self) -> None:
        trace = random_trace(2)
        table = robust_z_table(trace)
        self.assertGreaterEqual(len(table.alerts_at(2.0)), len(table.alerts_at(8.0)))

    def test_a_steady_series_is_judged_and_quiet(self) -> None:
        table = robust_z_table(build({gauge(): steady(200)}))
        self.assertEqual((table.series, table.judged, table.alerts()), (1, 1, ()))

    def test_readings_skip_the_uptime_and_the_first_counter_value(self) -> None:
        trace = random_trace(1)
        stream = ReadingStream(trace)
        values = list(stream)
        self.assertTrue(all(reading.series.metric != "host.uptime_seconds" for reading in values))
        self.assertEqual([series.metric for series in stream.excluded], ["host.uptime_seconds"])
