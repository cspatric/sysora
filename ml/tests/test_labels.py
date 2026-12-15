import unittest

from sysora_ml.evaluation import Series, Tick, Trace, TraceHeader, parse_timeline
from sysora_ml.training.labels import DuringFaults, FutureLevel, LabelError
from sysora_ml.training.runs import Run
from sysora_ml.training.windows import FeatureKey

TARGET = Series(0, "a", "percent", "gauge", ())
OTHER = Series(1, "b", "percent", "gauge", ())
KEY = FeatureKey.of("a")
HEADER = TraceHeader(
    schema=1, version="0.1.0", boot_id="b", started_at=0, interval_ms=1_000, resource={}
)


def run_of(values: list[float | None], timeline_text: str | None = None) -> Run:
    ticks = tuple(
        Tick(at=second * 1_000, values={OTHER: 0.0} if value is None else {TARGET: value})
        for second, value in enumerate(values)
    )
    timeline = parse_timeline(timeline_text) if timeline_text is not None else None
    return Run("run", Trace(HEADER, ticks, truncated=False), timeline)


def every_second(run: Run) -> list[int]:
    return [tick.at for tick in run.trace.ticks]


class FutureLevelTests(unittest.TestCase):
    def test_a_window_is_positive_when_the_level_is_reached_within_the_horizon(self) -> None:
        run = run_of([10, 10, 10, 10, 10, 50, 60, 70, 10, 10])
        rule = FutureLevel(KEY, level=50, horizon_ms=3_000)
        self.assertEqual(
            rule.label(run, every_second(run)),
            [False, False, True, True, True, None, None, None, None, None],
        )

    def test_a_window_already_in_breach_is_left_out_unless_asked_for(self) -> None:
        run = run_of([10, 10, 10, 10, 10, 50, 60, 70, 10, 10])
        rule = FutureLevel(KEY, level=50, horizon_ms=3_000, exclude_in_breach=False)
        labels = rule.label(run, every_second(run))
        self.assertEqual(labels[5], True)
        self.assertEqual(labels[6], True)
        self.assertEqual(labels[7], None)

    def test_a_horizon_the_trace_does_not_cover_is_never_labeled_negative(self) -> None:
        run = run_of([10, 10, 10, 10])
        rule = FutureLevel(KEY, level=50, horizon_ms=2_000)
        self.assertEqual(rule.label(run, every_second(run)), [False, False, None, None])

    def test_falling_to_a_level_is_the_other_direction(self) -> None:
        run = run_of([10, 10, 10, 2, 2, 10, 10, 10])
        rule = FutureLevel(KEY, level=5, horizon_ms=2_000, above=False)
        self.assertEqual(
            rule.label(run, every_second(run)),
            [False, True, True, None, None, False, None, None],
        )

    def test_a_target_that_is_missing_in_the_horizon_leaves_the_window_unlabeled(self) -> None:
        run = run_of([10, 10, None, 10, 10, 10])
        rule = FutureLevel(KEY, level=50, horizon_ms=2_000)
        self.assertEqual(
            rule.label(run, every_second(run)),
            [None, None, None, False, None, None],
        )

    def test_a_positive_does_not_need_every_round_of_the_horizon(self) -> None:
        run = run_of([10, None, 60, 10, 10])
        rule = FutureLevel(KEY, level=50, horizon_ms=2_000)
        self.assertEqual(rule.label(run, [0]), [True])

    def test_a_time_that_is_not_a_round_is_an_error(self) -> None:
        run = run_of([10, 10, 10])
        rule = FutureLevel(KEY, level=50, horizon_ms=1_000)
        with self.assertRaisesRegex(LabelError, "no round at 1500"):
            rule.label(run, [1_500])

    def test_the_horizon_must_be_positive(self) -> None:
        with self.assertRaises(LabelError):
            FutureLevel(KEY, level=50, horizon_ms=0)

    def test_the_rule_describes_itself(self) -> None:
        text = FutureLevel(KEY, level=90, horizon_ms=60_000).describe()
        self.assertEqual(
            text, "a reaches or exceeds 90 within 60 s from a state that is not already in breach"
        )
        text = FutureLevel(
            KEY, level=5, horizon_ms=1_500, above=False, exclude_in_breach=False
        ).describe()
        self.assertEqual(text, "a falls to or below 5 within 1.5 s")


TIMELINE = """schema = 1

[tolerance]
before_seconds = 2
after_seconds = 2

[[fault]]
id = "leak"
onset = 10000
end = 20000
domains = ["memory"]

[[fault]]
id = "burn"
onset = 40000
end = 50000
domains = ["cpu"]

[[fault]]
id = "anywhere"
onset = 70000
end = 75000
"""


class DuringFaultsTests(unittest.TestCase):
    def labels(self, domains: set[str], times: list[int]) -> list[bool | None]:
        run = run_of([0.0] * 80, TIMELINE)
        return DuringFaults(frozenset(domains)).label(run, times)

    def test_the_active_fault_is_positive_and_its_margins_are_left_out(self) -> None:
        self.assertEqual(
            self.labels({"memory"}, [5_000, 9_000, 10_000, 15_000, 20_000, 21_000, 23_000]),
            [False, None, True, True, True, None, False],
        )

    def test_a_fault_of_another_domain_is_a_negative(self) -> None:
        self.assertEqual(self.labels({"memory"}, [45_000]), [False])
        self.assertEqual(self.labels({"cpu"}, [45_000]), [True])

    def test_a_fault_without_domains_applies_to_every_model(self) -> None:
        self.assertEqual(self.labels({"memory"}, [72_000]), [True])
        self.assertEqual(self.labels({"storage"}, [72_000]), [True])

    def test_several_domains_can_be_asked_at_once(self) -> None:
        self.assertEqual(
            self.labels({"memory", "cpu"}, [15_000, 45_000, 60_000]), [True, True, False]
        )

    def test_a_run_without_a_timeline_cannot_be_labeled(self) -> None:
        run = run_of([0.0, 0.0])
        with self.assertRaisesRegex(LabelError, "no fault timeline"):
            DuringFaults(frozenset({"memory"})).label(run, [0])

    def test_the_rule_describes_itself(self) -> None:
        self.assertEqual(
            DuringFaults(frozenset({"memory", "container"})).describe(),
            "a fault of container, memory is active, from its onset to its end",
        )
        self.assertEqual(
            DuringFaults(frozenset()).describe(),
            "a fault of any domain is active, from its onset to its end",
        )


if __name__ == "__main__":
    unittest.main()
