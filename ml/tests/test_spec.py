import unittest

from sysora_ml.training.spec import SpecError, parse_duration, parse_feature
from sysora_ml.training.windows import FeatureKey


class DurationTests(unittest.TestCase):
    def test_every_unit_is_understood(self) -> None:
        self.assertEqual(parse_duration("500ms"), 500)
        self.assertEqual(parse_duration("30s"), 30_000)
        self.assertEqual(parse_duration("5m"), 300_000)
        self.assertEqual(parse_duration("2h"), 7_200_000)

    def test_a_fraction_and_spaces_are_accepted(self) -> None:
        self.assertEqual(parse_duration(" 1.5s "), 1_500)

    def test_bad_durations_are_refused(self) -> None:
        for text in ("10", "s", "1d", "-5s", "5 s", "", "0ms", "0.2ms"):
            with self.subTest(text=text), self.assertRaises(SpecError):
                parse_duration(text)


class FeatureTests(unittest.TestCase):
    def test_a_bare_metric_has_no_labels(self) -> None:
        self.assertEqual(parse_feature("mem.used_percent"), FeatureKey.of("mem.used_percent"))

    def test_labels_are_read_in_any_order_and_sorted(self) -> None:
        feature = parse_feature('net.rx_bytes_per_second{interface="eth0", direction="in"}')
        self.assertEqual(feature.labels, (("direction", "in"), ("interface", "eth0")))

    def test_a_value_may_hold_commas_slashes_and_escaped_quotes(self) -> None:
        feature = parse_feature(
            'cgroup.memory_used_percent{cgroup="user.slice/a,b.service",note="say \\"hi\\""}'
        )
        self.assertEqual(
            feature.labels,
            (("cgroup", "user.slice/a,b.service"), ("note", 'say "hi"')),
        )

    def test_the_rendering_of_a_feature_parses_back(self) -> None:
        original = FeatureKey.of("pressure.some_avg10", {"resource": "memory"})
        self.assertEqual(parse_feature(original.render()), original)

    def test_malformed_features_are_refused(self) -> None:
        for text in (
            "",
            "1abc",
            "a{b=1}",
            'a{b="1"',
            'a{b="1",b="2"}',
            'a{"b"="1"}',
            'a{b="open}',
            'a{b="1" c="2"}',
            "a{b}",
        ):
            with self.subTest(text=text), self.assertRaises(SpecError):
                parse_feature(text)


if __name__ == "__main__":
    unittest.main()
