import json
import unittest

from closeness import difference


class DifferenceTests(unittest.TestCase):
    def test_identical_documents_have_no_difference(self) -> None:
        document = {"a": [1, 2.5, "x", None, True], "b": {"c": [0.1, 0.2]}}
        self.assertIsNone(difference(document, json.loads(json.dumps(document))))

    def test_a_change_in_the_last_digits_of_a_float_is_ignored(self) -> None:
        left = {"output": [0.42919743103350941, 1.0e-3, -7.5e12]}
        right = {"output": [0.4291974310335094, 1.0000000000000002e-3, -7.500000000000001e12]}
        self.assertIsNone(difference(left, right))

    def test_values_near_zero_are_compared_with_an_absolute_floor(self) -> None:
        self.assertIsNone(difference([0.0], [1e-15]))
        self.assertIsNotNone(difference([0.0], [1e-9]))

    def test_a_real_change_in_a_float_is_reported_with_its_path(self) -> None:
        found = difference(
            {"models": {"m": {"cases": [{"output": [0.5, 0.25]}]}}},
            {"models": {"m": {"cases": [{"output": [0.5, 0.2501]}]}}},
        )
        self.assertIsNotNone(found)
        self.assertIn("$.models.m.cases[0].output[1]", found or "")

    def test_the_kind_of_a_number_must_match(self) -> None:
        self.assertIsNotNone(difference([1], [1.0]))
        self.assertIsNotNone(difference([True], [1]))

    def test_strings_and_nulls_must_match_exactly(self) -> None:
        self.assertIsNotNone(difference(["a"], ["b"]))
        self.assertIsNotNone(difference([None], [0]))

    def test_different_keys_and_lengths_are_reported(self) -> None:
        self.assertIn("keys", difference({"a": 1}, {"b": 1}) or "")
        self.assertIn("lengths", difference([1, 2], [1]) or "")

    def test_a_list_is_never_close_to_a_mapping(self) -> None:
        self.assertIsNotNone(difference([], {}))


if __name__ == "__main__":
    unittest.main()
