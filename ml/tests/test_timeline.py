import unittest

from sysora_ml.evaluation import Alert, AlertError, TimelineError, parse_alerts, parse_timeline

FINDING = (
    '{"record":"finding","schema":2,"boot_id":"b","seq":1,"resource":{},"at":5000,'
    '"observer":"threshold","rule":"storage.filesystem_full","domain":"storage",'
    '"severity":"critical","phase":"raised","metric":"fs.used_percent",'
    '"labels":{"mount":"/"},"summary":"s","evidence":{}}'
)

TIMELINE = """
schema = 1

[tolerance]
before_seconds = 30
after_seconds = 60

[[fault]]
id = "fill-1"
mechanism = "disk_fill"
onset = 100000
end = 200000
domains = ["storage"]
entities = ["fs.used_percent{mount=\\"/data\\"}"]

[[fault]]
id = "leak-1"
onset = 400000
end = 500000
before_seconds = 0
"""


class AlertTests(unittest.TestCase):
    def test_only_the_raised_findings_are_alerts(self) -> None:
        updated = FINDING.replace('"phase":"raised"', '"phase":"updated"')
        cleared = FINDING.replace('"phase":"raised"', '"phase":"cleared"')
        incident = '{"record":"incident","schema":2,"change":"opened"}'
        lines = [FINDING, updated, cleared, incident, "", "  "]
        (alert,) = list(parse_alerts(lines))
        self.assertEqual(alert.at, 5000)
        self.assertEqual(alert.domain, "storage")
        self.assertEqual(alert.rule, "storage.filesystem_full")
        self.assertEqual(alert.labels, (("mount", "/"),))
        self.assertEqual(alert.subject(), 'fs.used_percent{mount="/"}')

    def test_a_record_of_another_schema_is_refused(self) -> None:
        with self.assertRaises(AlertError):
            list(parse_alerts([FINDING.replace('"schema":2', '"schema":3')]))

    def test_a_line_that_is_not_a_record_is_refused(self) -> None:
        with self.assertRaises(AlertError):
            list(parse_alerts(["{}"]))
        with self.assertRaises(AlertError):
            list(parse_alerts(["nope"]))

    def test_a_finding_without_a_subject_is_refused(self) -> None:
        broken = FINDING.replace('"metric":"fs.used_percent",', "")
        with self.assertRaises(AlertError):
            list(parse_alerts([broken]))

    def test_an_alert_without_labels_renders_its_metric_only(self) -> None:
        alert = Alert(1, "o", "r", "memory", "warning", "mem.used_percent", ())
        self.assertEqual(alert.subject(), "mem.used_percent")


class TimelineTests(unittest.TestCase):
    def test_faults_inherit_the_default_tolerance_and_can_override_it(self) -> None:
        timeline = parse_timeline(TIMELINE)
        fill, leak = timeline.faults
        self.assertEqual((fill.before_ms, fill.after_ms), (30_000, 60_000))
        self.assertEqual((leak.before_ms, leak.after_ms), (0, 60_000))
        self.assertEqual(fill.window_start, 70_000)
        self.assertEqual(fill.window_end, 260_000)
        self.assertEqual(fill.domains, frozenset({"storage"}))
        self.assertEqual(fill.mechanism, "disk_fill")
        self.assertEqual(leak.domains, frozenset())

    def test_a_fault_admits_alerts_in_its_window_and_domain(self) -> None:
        fill = parse_timeline(TIMELINE).faults[0]
        inside = Alert(150_000, "o", "r", "storage", "warning", "m", ())
        other_domain = Alert(150_000, "o", "r", "memory", "warning", "m", ())
        early = Alert(60_000, "o", "r", "storage", "warning", "m", ())
        lead = Alert(70_000, "o", "r", "storage", "warning", "m", ())
        self.assertTrue(fill.admits(inside))
        self.assertFalse(fill.admits(other_domain))
        self.assertTrue(fill.covers(other_domain.at))
        self.assertFalse(fill.admits(early))
        self.assertTrue(fill.admits(lead))

    def test_a_fault_without_any_tolerance_is_refused(self) -> None:
        text = 'schema = 1\n[[fault]]\nid = "x"\nonset = 1\nend = 2\n'
        with self.assertRaises(TimelineError):
            parse_timeline(text)

    def test_a_timeline_needs_the_supported_schema(self) -> None:
        with self.assertRaises(TimelineError):
            parse_timeline("schema = 2\n")
        with self.assertRaises(TimelineError):
            parse_timeline("")

    def test_ids_must_be_unique_and_present(self) -> None:
        base = "schema = 1\n[tolerance]\nbefore_seconds = 0\nafter_seconds = 0\n"
        twice = base + '[[fault]]\nid = "a"\nonset = 1\nend = 2\n' * 2
        with self.assertRaises(TimelineError):
            parse_timeline(twice)
        with self.assertRaises(TimelineError):
            parse_timeline(base + "[[fault]]\nonset = 1\nend = 2\n")

    def test_a_fault_cannot_end_before_it_starts(self) -> None:
        text = (
            "schema = 1\n[tolerance]\nbefore_seconds = 0\nafter_seconds = 0\n"
            '[[fault]]\nid = "a"\nonset = 5\nend = 2\n'
        )
        with self.assertRaises(TimelineError):
            parse_timeline(text)

    def test_times_may_be_dates_with_a_zone_and_never_without_one(self) -> None:
        head = "schema = 1\n[tolerance]\nbefore_seconds = 0\nafter_seconds = 0\n"
        zoned = (
            head + '[[fault]]\nid = "a"\nonset = 2026-12-14T10:00:00Z\nend = 2026-12-14T10:05:00Z\n'
        )
        fault = parse_timeline(zoned).faults[0]
        self.assertEqual(fault.end - fault.onset, 300_000)
        naive = (
            head + '[[fault]]\nid = "a"\nonset = 2026-12-14T10:00:00\nend = 2026-12-14T10:05:00\n'
        )
        with self.assertRaises(TimelineError):
            parse_timeline(naive)

    def test_conditions_name_what_to_ignore(self) -> None:
        text = (
            "schema = 1\n"
            '[[condition]]\nid = "full"\ndomains = ["storage"]\nmetrics = ["fs.used_percent"]\n'
            '[[condition]]\nid = "late"\nmetrics = ["x"]\nstart = 10\nend = 20\n'
        )
        full, late = parse_timeline(text).conditions
        hit = Alert(5, "o", "r", "storage", "warning", "fs.used_percent", ())
        other_metric = Alert(5, "o", "r", "storage", "warning", "fs.avail_bytes", ())
        self.assertTrue(full.matches(hit))
        self.assertFalse(full.matches(other_metric))
        inside = Alert(15, "o", "r", "x", "warning", "x", ())
        outside = Alert(25, "o", "r", "x", "warning", "x", ())
        self.assertTrue(late.matches(inside))
        self.assertFalse(late.matches(outside))

    def test_a_condition_can_name_the_labels_of_the_alert(self) -> None:
        text = (
            "schema = 1\n"
            '[[condition]]\nid = "root"\ndomains = ["storage"]\n'
            '[condition.labels]\nmount = "/"\n'
        )
        (root,) = parse_timeline(text).conditions
        on_root = Alert(5, "o", "r", "storage", "warning", "m", (("mount", "/"),))
        elsewhere = Alert(5, "o", "r", "storage", "warning", "m", (("mount", "/data"),))
        self.assertTrue(root.matches(on_root))
        self.assertFalse(root.matches(elsewhere))
        self.assertFalse(root.matches(Alert(5, "o", "r", "storage", "warning", "m", ())))
        bad = 'schema = 1\n[[condition]]\nid = "a"\ndomains = ["x"]\nlabels = "mount"\n'
        with self.assertRaises(TimelineError):
            parse_timeline(bad)

    def test_a_condition_that_would_hide_everything_is_refused(self) -> None:
        with self.assertRaises(TimelineError):
            parse_timeline('schema = 1\n[[condition]]\nid = "all"\n')
        with self.assertRaises(TimelineError):
            parse_timeline('schema = 1\n[[condition]]\ndomains = ["x"]\n')
        twice = 'schema = 1\n[[condition]]\nid = "a"\ndomains = ["x"]\n' * 2
        with self.assertRaises(TimelineError):
            parse_timeline(twice)
        backwards = 'schema = 1\n[[condition]]\nid = "a"\ndomains = ["x"]\nstart = 9\nend = 1\n'
        with self.assertRaises(TimelineError):
            parse_timeline(backwards)

    def test_negative_tolerances_are_refused(self) -> None:
        text = "schema = 1\n[tolerance]\nbefore_seconds = -1\nafter_seconds = 0\n"
        with self.assertRaises(TimelineError):
            parse_timeline(text)

    def test_faults_are_sorted_by_onset(self) -> None:
        head = "schema = 1\n[tolerance]\nbefore_seconds = 0\nafter_seconds = 0\n"
        text = (
            head
            + '[[fault]]\nid = "late"\nonset = 9\nend = 10\n'
            + '[[fault]]\nid = "early"\nonset = 1\nend = 2\n'
        )
        self.assertEqual([fault.id for fault in parse_timeline(text).faults], ["early", "late"])
