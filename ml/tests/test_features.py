import json
import math
import unittest
from pathlib import Path

from sysora_ml.features import (
    CLIP,
    KINDS,
    PERIODS,
    SPEC_ID,
    SPEC_VERSION,
    STATISTICS,
    FeatureDef,
    FeatureError,
    FeatureSet,
    NotReadyError,
    insufficient,
    ready,
    unavailable,
)
from sysora_ml.features.golden import TOLERANCE, build, render

GOLDEN = Path(__file__).parent / "fixtures" / "features" / "golden-v1.json"


def window(window_size: int = 3, mean: float = 0.0, std: float = 1.0) -> FeatureDef:
    return FeatureDef("window", series="a.b", window=window_size, mean=mean, std=std)


def summary(stats: list[str]) -> FeatureDef:
    return FeatureDef(
        "summary",
        series="a.b",
        over=4,
        stats=tuple(stats),
        means=tuple(0.0 for _ in stats),
        stds=tuple(1.0 for _ in stats),
    )


class ClosedFormTests(unittest.TestCase):
    def test_window_normalizes_and_keeps_the_newest_points(self) -> None:
        feature_set = FeatureSet([window(2, mean=10.0, std=2.0)])
        result = feature_set.extract([ready([0.0, 12.0, 16.0])])
        self.assertEqual(result.values, [1.0, 3.0])

    def test_window_clips_to_the_documented_bound(self) -> None:
        result = FeatureSet([window(2)]).extract([ready([1e9, -1e9])])
        self.assertEqual(result.values, [CLIP, -CLIP])

    def test_delta_takes_first_differences_of_window_plus_one_points(self) -> None:
        feature_set = FeatureSet([FeatureDef("delta", series="a.b", window=3, mean=0.0, std=1.0)])
        self.assertEqual(feature_set.points_needed(0), 4)
        result = feature_set.extract([ready([1.0, 3.0, 2.0, 6.0])])
        self.assertEqual(result.values, [2.0, -1.0, 4.0])

    def test_summary_statistics_match_hand_computed_values(self) -> None:
        feature_set = FeatureSet([summary(list(STATISTICS))])
        result = feature_set.extract([ready([1.0, 2.0, 3.0, 6.0])])
        last, mean, std, low, high, slope, change = result.values
        self.assertEqual((last, mean, low, high, change), (6.0, 3.0, 1.0, 6.0, 5.0))
        self.assertAlmostEqual(std, math.sqrt(3.5))
        self.assertAlmostEqual(slope, 1.6)

    def test_a_constant_series_has_no_spread_and_no_slope(self) -> None:
        result = FeatureSet([summary(["std", "slope", "change"])]).extract([ready([5.0] * 4)])
        self.assertEqual(result.values, [0.0, 0.0, 0.0])

    def test_calendar_cycles_start_at_midnight_on_a_thursday(self) -> None:
        feature_set = FeatureSet([FeatureDef("calendar", periods=tuple(PERIODS))])
        result = feature_set.extract([unavailable()], clock=0.0)
        hour_sin, hour_cos, day_sin, day_cos = result.values
        self.assertAlmostEqual(hour_sin, 0.0)
        self.assertAlmostEqual(hour_cos, 1.0)
        self.assertAlmostEqual(day_sin, math.sin(2 * math.pi * 3 / 7))
        self.assertAlmostEqual(day_cos, math.cos(2 * math.pi * 3 / 7))
        noon = feature_set.extract([unavailable()], clock=43_200.0)
        self.assertAlmostEqual(noon.values[0], 0.0)
        self.assertAlmostEqual(noon.values[1], -1.0)

    def test_missing_data_stops_extraction_and_names_the_feature(self) -> None:
        feature_set = FeatureSet([window(), window()])
        with self.assertRaises(NotReadyError) as raised:
            feature_set.extract([ready([1.0, 2.0, 3.0]), unavailable()])
        self.assertEqual(raised.exception.feature, 1)
        self.assertEqual(raised.exception.state, {"state": "unavailable"})
        with self.assertRaises(NotReadyError) as short:
            feature_set.extract([ready([1.0, 2.0]), ready([1.0, 2.0, 3.0])])
        self.assertEqual(short.exception.state, {"state": "insufficient", "have": 2, "need": 3})
        with self.assertRaises(NotReadyError) as reported:
            feature_set.extract([insufficient(1, 3), ready([1.0, 2.0, 3.0])])
        self.assertEqual(reported.exception.state["have"], 1)

    def test_a_non_finite_reading_is_never_passed_on(self) -> None:
        with self.assertRaises(NotReadyError) as raised:
            FeatureSet([window()]).extract([ready([1.0, float("nan"), 2.0])])
        self.assertEqual(raised.exception.state, {"state": "non_finite"})

    def test_calendar_without_a_clock_is_not_ready(self) -> None:
        feature_set = FeatureSet([FeatureDef("calendar", periods=("hour",))])
        with self.assertRaises(NotReadyError) as raised:
            feature_set.extract([unavailable()], clock=None)
        self.assertEqual(raised.exception.state, {"state": "no_clock"})

    def test_optional_features_become_zeros_with_an_explicit_mask(self) -> None:
        optional = FeatureDef("window", series="c.d", window=2, mean=0.0, std=1.0, optional=True)
        feature_set = FeatureSet([window(1), optional])
        self.assertEqual(feature_set.output_len, 1 + 3)
        absent = feature_set.extract([ready([4.0]), unavailable()])
        self.assertEqual(absent.values, [4.0, 0.0, 0.0, 0.0])
        self.assertEqual(absent.missing, [(1, {"state": "unavailable"})])
        present = feature_set.extract([ready([4.0]), ready([1.0, 2.0])])
        self.assertEqual(present.values, [4.0, 1.0, 2.0, 1.0])
        self.assertEqual(present.missing, [])


class ValidationTests(unittest.TestCase):
    def reject(self, *definitions: FeatureDef) -> None:
        with self.assertRaises(FeatureError):
            FeatureSet(list(definitions))

    def test_structural_problems_are_rejected(self) -> None:
        self.reject()
        self.reject(FeatureDef("window", series=" ", window=3, mean=0.0, std=1.0))
        self.reject(FeatureDef("window", series="a.b", mean=0.0, std=1.0))
        self.reject(FeatureDef("window", series="a.b", window=0, mean=0.0, std=1.0))
        self.reject(FeatureDef("window", series="a.b", window=5000, mean=0.0, std=1.0))
        self.reject(FeatureDef("window", series="a.b", window=3, mean=0.0, std=0.0))
        self.reject(FeatureDef("window", series="a.b", window=3, mean=float("nan"), std=1.0))
        self.reject(FeatureDef("window", series="a.b", window=3, mean=0.0, std=1.0, over=2))
        self.reject(FeatureDef("nonsense", series="a.b"))

    def test_summary_and_calendar_problems_are_rejected(self) -> None:
        self.reject(
            FeatureDef("summary", series="a.b", over=1, stats=("last",), means=(0.0,), stds=(1.0,))
        )
        self.reject(FeatureDef("summary", series="a.b", over=4, stats=(), means=(), stds=()))
        self.reject(
            FeatureDef(
                "summary",
                series="a.b",
                over=4,
                stats=("last", "last"),
                means=(0.0, 0.0),
                stds=(1.0, 1.0),
            )
        )
        self.reject(FeatureDef("summary", series="a.b", over=4, stats=("last",), means=(), stds=()))
        self.reject(
            FeatureDef(
                "summary", series="a.b", over=4, stats=("median",), means=(0.0,), stds=(1.0,)
            )
        )
        self.reject(FeatureDef("calendar", periods=()))
        self.reject(FeatureDef("calendar", periods=("year",)))
        self.reject(FeatureDef("calendar", periods=("hour",), series="a.b"))

    def test_unknown_fields_are_rejected_when_parsing(self) -> None:
        with self.assertRaises(FeatureError):
            FeatureDef.from_mapping({"kind": "window", "extra": 1})
        with self.assertRaises(FeatureError):
            FeatureDef.from_mapping({"series": "a.b"})

    def test_mapping_round_trip_keeps_the_definition(self) -> None:
        definition = summary(["last", "mean"])
        self.assertEqual(FeatureDef.from_mapping(definition.to_mapping()), definition)


class GoldenTests(unittest.TestCase):
    def test_the_committed_file_is_what_the_generator_writes(self) -> None:
        self.assertEqual(GOLDEN.read_text(encoding="utf-8"), render())

    def test_the_file_names_the_spec_and_the_tolerance(self) -> None:
        document = json.loads(GOLDEN.read_text(encoding="utf-8"))
        self.assertEqual(document["spec"], SPEC_ID)
        self.assertEqual(document["version"], SPEC_VERSION)
        self.assertEqual(document["tolerance"], TOLERANCE)

    def test_the_cases_cover_every_kind_and_statistic(self) -> None:
        cases = build()["cases"]
        kinds = {item["kind"] for case in cases for item in case["features"]}
        stats = {
            name for case in cases for item in case["features"] for name in item.get("stats", [])
        }
        self.assertEqual(kinds, set(KINDS))
        self.assertEqual(stats, set(STATISTICS))
        errors = {
            case["expected"]["error"]["state"]["state"]
            for case in cases
            if "error" in case["expected"]
        }
        self.assertEqual(errors, {"insufficient", "unavailable", "non_finite", "no_clock"})

    def test_a_changed_implementation_no_longer_matches_the_file(self) -> None:
        document = json.loads(GOLDEN.read_text(encoding="utf-8"))
        document["cases"][0]["expected"]["values"][0] += 1e-3
        self.assertNotEqual(json.dumps(document, indent=2, sort_keys=True) + "\n", render())


if __name__ == "__main__":
    unittest.main()
