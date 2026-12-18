import json
import tempfile
import unittest
from pathlib import Path

from sysora_ml.evaluation import AlertError, Condition, Fault
from sysora_ml.evaluation.stability import (
    Event,
    flapping_of_alerts,
    flapping_of_events,
    opens_per_hour,
    parse_events,
    read_events,
    reopens_per_hour,
)
from tracekit import START

SECOND = 1_000
HOUR = 3_600
SPAN = (START, START + 2 * HOUR * SECOND)


def record(second: int, phase: str, metric: str = "mem.used_percent", rule: str = "r") -> str:
    return json.dumps(
        {
            "record": "finding",
            "schema": 2,
            "phase": phase,
            "at": START + second * SECOND,
            "observer": "threshold",
            "rule": rule,
            "domain": "memory",
            "severity": "warning",
            "metric": metric,
            "labels": {},
        }
    )


FAULT = Fault(
    "f",
    "mechanism",
    START + 3_000 * SECOND,
    START + 3_100 * SECOND,
    0,
    60 * SECOND,
    frozenset(),
    (),
)


class ReaderTests(unittest.TestCase):
    def test_every_phase_of_a_finding_is_read(self) -> None:
        events = list(
            parse_events([record(1, "raised"), record(2, "updated"), record(3, "cleared")])
        )
        self.assertEqual([event.phase for event in events], ["raised", "updated", "cleared"])
        self.assertEqual(events[0].alert.metric, "mem.used_percent")

    def test_incident_records_and_blank_lines_are_skipped(self) -> None:
        incident = json.dumps({"record": "incident", "schema": 2, "phase": "opened"})
        self.assertEqual(list(parse_events(["", incident, record(1, "raised")])).__len__(), 1)

    def test_bad_records_are_refused(self) -> None:
        for text in (
            "{",
            "[]",
            json.dumps({"record": "finding", "schema": 1}),
            record(1, "exploded"),
            json.dumps({"record": "finding", "schema": 2, "phase": "raised"}),
        ):
            with self.assertRaises(AlertError, msg=text):
                list(parse_events([text]))

    def test_the_file_reader_sorts_by_time(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "alerts.jsonl"
            path.write_text(
                record(9, "cleared") + "\n" + record(2, "raised") + "\n", encoding="utf-8"
            )
            self.assertEqual([event.phase for event in read_events(path)], ["raised", "cleared"])


class FlappingTests(unittest.TestCase):
    def events(self, *items: tuple[int, str, str]) -> list[Event]:
        return list(
            parse_events([record(second, phase, metric) for second, phase, metric in items])
        )

    def test_opens_reopens_and_closes_are_counted_in_fault_free_time_only(self) -> None:
        events = self.events(
            (100, "raised", "a"),
            (160, "cleared", "a"),
            (200, "raised", "a"),
            (260, "cleared", "a"),
            (300, "raised", "b"),
            (3_020, "raised", "a"),
            (3_050, "cleared", "a"),
        )
        result = flapping_of_events(SPAN, [FAULT], events)
        self.assertEqual((result.opens, result.reopens, result.closes), (3, 1, 2))
        self.assertAlmostEqual(result.hours, (2 * HOUR - 160) / HOUR, places=6)

    def test_a_reopening_after_a_fault_window_still_counts(self) -> None:
        events = self.events(
            (3_020, "raised", "a"), (3_200, "cleared", "a"), (5_000, "raised", "a")
        )
        result = flapping_of_events(SPAN, [FAULT], events)
        self.assertEqual((result.opens, result.reopens), (1, 1))

    def test_known_conditions_do_not_count(self) -> None:
        events = self.events((100, "raised", "a"), (200, "raised", "b"))
        known = Condition("c", frozenset(), frozenset({"a"}), None, None)
        result = flapping_of_events(SPAN, [], events, [known])
        self.assertEqual(result.opens, 1)

    def test_alerts_have_opens_and_no_known_closes(self) -> None:
        events = self.events((100, "raised", "a"), (900, "raised", "a"))
        alerts = [event.alert for event in events]
        result = flapping_of_alerts(SPAN, [], alerts)
        self.assertEqual((result.opens, result.reopens, result.closes), (2, 1, None))

    def test_rates_need_fault_free_time(self) -> None:
        events = self.events((100, "raised", "a"), (900, "raised", "a"))
        runs = [flapping_of_events(SPAN, [], events)]
        self.assertAlmostEqual(opens_per_hour(runs) or 0.0, 1.0)
        self.assertAlmostEqual(reopens_per_hour(runs) or 0.0, 0.5)
        covering = Fault("all", "m", SPAN[0] - 1, SPAN[1] + 1, 0, 0, frozenset(), ())
        none = [flapping_of_events(SPAN, [covering], [])]
        self.assertIsNone(opens_per_hour(none))
        self.assertIsNone(reopens_per_hour(none))
        self.assertIsNone(opens_per_hour([]))
