import json
import unittest

from sysora_ml.bench.cells import cell, estimate_json, plain, unavailable
from sysora_ml.bench.render import render_json
from sysora_ml.bench.sections import UNSPECIFIED, restrict
from sysora_ml.evaluation.metrics import (
    Estimate,
    FaultOutcome,
    Interval,
    RunScore,
    median_delay_seconds,
    recall,
)


def score(outcomes: tuple[FaultOutcome, ...]) -> RunScore:
    return RunScore(
        faults=len(outcomes),
        detected=sum(1 for item in outcomes if item.detected),
        alerts=7,
        relevant=3,
        unattributed=1,
        spurious=3,
        known=0,
        fault_free_ms=1_000,
        delays_ms=tuple(item.delay_ms for item in outcomes if item.delay_ms is not None),
        outcomes=outcomes,
    )


class CellTests(unittest.TestCase):
    def test_a_missing_value_says_why_and_is_never_a_number(self) -> None:
        text = cell({"value": None, "interval": None, "reason": "no fault was detected"})
        self.assertEqual(text, "unavailable (no fault was detected)")

    def test_a_value_with_an_interval_shows_both_and_the_level(self) -> None:
        value = {
            "value": 0.5,
            "interval": {"low": 0.25, "high": 0.75, "level": 0.95, "resamples": 10},
            "reason": None,
        }
        self.assertEqual(cell(value, 2), "0.50 [0.25, 0.75] at 95%")
        self.assertEqual(cell(value, 1, " s"), "0.5 s [0.2 s, 0.8 s] at 95%")

    def test_a_value_without_an_interval_says_why_there_is_none(self) -> None:
        text = cell({"value": 0.5, "interval": None, "reason": "too few runs"}, 2)
        self.assertEqual(text, "0.50 (no interval: too few runs)")

    def test_no_cell_at_all_is_a_dash(self) -> None:
        self.assertEqual(cell(None), "-")
        self.assertEqual(plain(None), "-")

    def test_a_plain_number_is_formatted_with_its_unit(self) -> None:
        self.assertEqual(plain(1.23456, 2), "1.23")
        self.assertEqual(plain(1.5, 1, " s"), "1.5 s")
        self.assertEqual(plain(0.0, 3), "0.000")

    def test_an_estimate_is_written_with_every_part(self) -> None:
        interval = Interval(0.1, 0.9, 0.95, 100)
        self.assertEqual(
            estimate_json(Estimate(0.4, interval, None)),
            {
                "value": 0.4,
                "interval": {"low": 0.1, "high": 0.9, "level": 0.95, "resamples": 100},
                "reason": None,
            },
        )
        self.assertEqual(
            estimate_json(Estimate(None, None, "nothing")),
            {"value": None, "interval": None, "reason": "nothing"},
        )

    def test_unavailable_carries_only_a_reason(self) -> None:
        self.assertEqual(
            unavailable("not given"), {"value": None, "interval": None, "reason": "not given"}
        )


class RenderJsonTests(unittest.TestCase):
    def test_keys_are_sorted_and_the_text_ends_with_a_newline(self) -> None:
        text = render_json({"b": 1, "a": {"d": 2, "c": [3, 4]}})
        self.assertTrue(text.endswith("\n"))
        self.assertLess(text.index('"a"'), text.index('"b"'))
        self.assertLess(text.index('"c"'), text.index('"d"'))
        self.assertEqual(json.loads(text), {"a": {"c": [3, 4], "d": 2}, "b": 1})

    def test_the_same_document_always_gives_the_same_text(self) -> None:
        document = {"x": [1.5, None, "text"], "y": {"z": True}}
        self.assertEqual(render_json(document), render_json(dict(reversed(document.items()))))


class RestrictTests(unittest.TestCase):
    def setUp(self) -> None:
        self.outcomes = (
            FaultOutcome("a", True, 4_000, 1),
            FaultOutcome("b", False, None, 0),
            FaultOutcome("c", True, 8_000, 2),
        )
        self.mechanisms = {"a": "memory_growth", "b": "cpu_saturation", "c": "memory_growth"}

    def test_only_the_faults_of_the_class_are_kept(self) -> None:
        part = restrict(score(self.outcomes), self.mechanisms, "memory_growth")
        assert part is not None
        self.assertEqual((part.faults, part.detected), (2, 2))
        self.assertEqual(part.delays_ms, (4_000, 8_000))
        self.assertEqual([item.fault for item in part.outcomes], ["a", "c"])

    def test_a_missed_fault_counts_in_the_class_it_belongs_to(self) -> None:
        part = restrict(score(self.outcomes), self.mechanisms, "cpu_saturation")
        assert part is not None
        self.assertEqual((part.faults, part.detected), (1, 0))
        self.assertEqual(part.delays_ms, ())

    def test_a_run_without_a_fault_of_the_class_is_left_out(self) -> None:
        self.assertIsNone(restrict(score(self.outcomes), self.mechanisms, "io_limit"))
        self.assertIsNone(restrict(score(()), {}, "memory_growth"))

    def test_the_alert_counts_of_the_run_do_not_leak_into_a_class(self) -> None:
        part = restrict(score(self.outcomes), self.mechanisms, "memory_growth")
        assert part is not None
        self.assertEqual(
            (part.alerts, part.relevant, part.spurious, part.fault_free_ms), (0, 0, 0, 0)
        )

    def test_the_class_statistics_use_only_its_faults(self) -> None:
        part = restrict(score(self.outcomes), self.mechanisms, "memory_growth")
        other = restrict(score(self.outcomes), self.mechanisms, "cpu_saturation")
        assert part is not None and other is not None
        self.assertEqual(recall([part]), 1.0)
        self.assertEqual(recall([other]), 0.0)
        self.assertEqual(median_delay_seconds([part]), 6.0)
        self.assertIsNone(median_delay_seconds([other]))

    def test_a_fault_with_no_mechanism_is_a_class_of_its_own(self) -> None:
        self.assertEqual(UNSPECIFIED, "unspecified")
        part = restrict(score(self.outcomes), {"a": UNSPECIFIED, "b": "x", "c": "x"}, UNSPECIFIED)
        assert part is not None
        self.assertEqual(part.faults, 1)


if __name__ == "__main__":
    unittest.main()
