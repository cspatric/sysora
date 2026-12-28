import json
import tempfile
import unittest
from dataclasses import replace
from pathlib import Path
from typing import Any

from sysora_ml.provenance import NEVER_TRAINABLE_TERMS, OPERATOR_OWNED, TERMS
from sysora_ml.trajectories.contamination import (
    ReferenceEntry,
    ReferenceFileError,
    ReferenceIndex,
    digest,
    load_references,
    normalize,
    normalize_patch,
    shingles,
)
from sysora_ml.trajectories.gates import (
    CONTAMINATION_GATE,
    LICENSE_GATE,
    POISONING_GATE,
    PRIVACY_GATE,
    TERMS_GATE,
    GatePolicy,
    apply_gates,
    check_record,
    contamination_gate,
    license_gate,
    poisoning_gate,
    privacy_gate,
    rejection_counts,
    terms_gate,
)
from sysora_ml.trajectories.record import Trajectory
from test_trajectories_builders import PATCH, record

POLICY = GatePolicy()
WORDS = " ".join(f"word{number}" for number in range(30))


def gates_of(**changes: Any) -> list[str]:
    return [item.gate for item in check_record(record(**changes), "sft", POLICY)]


def index_of(*texts: str, size: int = 5, threshold: float = 0.8) -> ReferenceIndex:
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / "references.jsonl"
        path.write_text(
            "".join(
                json.dumps({"id": f"ref-{number}", "text": text}) + "\n"
                for number, text in enumerate(texts)
            ),
            encoding="utf-8",
        )
        return ReferenceIndex(load_references(path, size), size, threshold)


class TermsGateTests(unittest.TestCase):
    def test_only_the_trainable_terms_pass_by_default(self) -> None:
        passed = {terms: terms_gate(record(terms=terms), POLICY) is None for terms in TERMS}
        self.assertEqual(
            passed,
            {
                "open-weights-permissive": True,
                "open-weights-restricted": False,
                "hosted-forbids-training": False,
                "operator-own": True,
                "unknown": False,
            },
        )

    def test_the_rejection_names_the_gate_the_model_and_the_terms(self) -> None:
        found = terms_gate(record(terms="hosted-forbids-training", model="hosted-model"), POLICY)
        assert found is not None
        self.assertEqual(found.gate, TERMS_GATE)
        self.assertIn("'hosted-model'", found.reason)
        self.assertIn("hosted-forbids-training", found.reason)

    def test_restricted_weights_can_be_allowed_on_purpose(self) -> None:
        policy = GatePolicy(allowed_terms=POLICY.allowed_terms | {"open-weights-restricted"})
        self.assertIsNone(terms_gate(record(terms="open-weights-restricted"), policy))

    def test_a_policy_can_never_allow_hosted_or_unknown_terms(self) -> None:
        for terms in NEVER_TRAINABLE_TERMS:
            with self.assertRaises(ValueError):
                GatePolicy(allowed_terms=frozenset({terms}))


class LicenseGateTests(unittest.TestCase):
    def test_permissive_and_operator_owned_repositories_pass(self) -> None:
        for license_text in ("MIT", "Apache-2.0", "MIT OR GPL-3.0-only", OPERATOR_OWNED):
            with self.subTest(license_text):
                self.assertIsNone(license_gate(record(repository_license=license_text), POLICY))

    def test_copyleft_and_unknown_licenses_are_rejected(self) -> None:
        for license_text in (
            "GPL-3.0-only",
            "MIT AND GPL-3.0-only",
            "LicenseRef-vendor-terms",
            "AGPL-3.0-or-later",
        ):
            with self.subTest(license_text):
                found = license_gate(record(repository_license=license_text), POLICY)
                assert found is not None
                self.assertEqual(found.gate, LICENSE_GATE)
                self.assertIn("'repo-a'", found.reason)

    def test_an_incident_without_a_repository_has_no_license_to_check(self) -> None:
        self.assertIsNone(license_gate(record(repository=None), POLICY))

    def test_a_license_can_be_added_to_the_allowlist(self) -> None:
        policy = GatePolicy(allowed_licenses=POLICY.allowed_licenses | {"MPL-2.0"})
        self.assertIsNotNone(license_gate(record(repository_license="MPL-2.0"), POLICY))
        self.assertIsNone(license_gate(record(repository_license="MPL-2.0"), policy))


def with_outcomes(**changes: Any) -> Trajectory:
    base = record()
    return replace(base, outcomes=replace(base.outcomes, **changes))


class PoisoningGateTests(unittest.TestCase):
    def test_a_verified_accepted_outcome_enters_both_purposes(self) -> None:
        for purpose in ("sft", "preference"):
            self.assertIsNone(poisoning_gate(record(), purpose))

    def test_an_unverified_outcome_never_enters_training(self) -> None:
        for purpose in ("sft", "preference"):
            found = poisoning_gate(record(verified=False, verdict="none"), purpose)
            assert found is not None
            self.assertEqual(found.gate, POISONING_GATE)
            self.assertIn("analysis only", found.reason)

    def test_a_verified_rejection_is_useful_for_preferences_only(self) -> None:
        failed = record(verdict="reject", regression=None)
        self.assertIsNone(poisoning_gate(failed, "preference"))
        found = poisoning_gate(failed, "sft")
        assert found is not None
        self.assertIn("reject", found.reason)

    def test_an_inconclusive_verdict_is_not_a_label_for_any_purpose(self) -> None:
        unclear = with_outcomes(verifier_verdict="inconclusive")
        for purpose in ("sft", "preference"):
            found = poisoning_gate(unclear, purpose)
            assert found is not None
            self.assertIn("inconclusive", found.reason)

    def test_a_regression_blocks_supervised_training_even_if_the_verdict_says_accept(self) -> None:
        found = poisoning_gate(with_outcomes(regression=True), "sft")
        assert found is not None
        self.assertIn("regression", found.reason)

    def test_a_person_who_rejected_the_outcome_blocks_supervised_training(self) -> None:
        found = poisoning_gate(record(human="rejected"), "sft")
        assert found is not None
        self.assertIn("person", found.reason)

    def test_a_human_acceptance_does_not_replace_the_verifier(self) -> None:
        unverified = record(verified=False, verdict="none", human="accepted")
        self.assertIsNotNone(poisoning_gate(unverified, "sft"))
        self.assertIsNotNone(poisoning_gate(unverified, "preference"))


class PrivacyGateTests(unittest.TestCase):
    def test_only_redacted_trajectories_pass(self) -> None:
        self.assertIsNone(privacy_gate(record()))
        found = privacy_gate(record(redacted=False))
        assert found is not None
        self.assertEqual(found.gate, PRIVACY_GATE)

    def test_the_privacy_gate_applies_to_analysis_too(self) -> None:
        reasons = check_record(record(redacted=False), "analysis", POLICY)
        self.assertEqual([item.gate for item in reasons], [PRIVACY_GATE])


class PurposeTests(unittest.TestCase):
    def test_a_good_trajectory_passes_every_purpose(self) -> None:
        for purpose in ("sft", "preference", "analysis"):
            self.assertEqual(check_record(record(), purpose, POLICY), ())

    def test_analysis_keeps_what_training_must_drop(self) -> None:
        bad = record(
            terms="hosted-forbids-training", repository_license="GPL-3.0-only", verified=False
        )
        self.assertEqual(check_record(bad, "analysis", POLICY), ())
        self.assertEqual(
            sorted(item.gate for item in check_record(bad, "sft", POLICY)),
            [LICENSE_GATE, POISONING_GATE, TERMS_GATE],
        )

    def test_every_reason_is_reported_not_only_the_first(self) -> None:
        self.assertEqual(
            gates_of(redacted=False, terms="unknown", repository_license="GPL-2.0-only"),
            [PRIVACY_GATE, TERMS_GATE, LICENSE_GATE],
        )

    def test_an_unknown_purpose_is_an_error(self) -> None:
        with self.assertRaises(ValueError):
            check_record(record(), "evaluation", POLICY)

    def test_the_contamination_gate_runs_for_training_purposes_only(self) -> None:
        index = index_of(record().task_text)
        self.assertEqual(
            [item.gate for item in check_record(record(), "sft", POLICY, index)],
            [CONTAMINATION_GATE],
        )
        self.assertEqual(check_record(record(), "analysis", POLICY, index), ())

    def test_without_a_reference_index_nothing_is_checked_for_contamination(self) -> None:
        self.assertEqual(check_record(record(), "sft", POLICY, None), ())


class ApplyGatesTests(unittest.TestCase):
    def test_accepted_and_rejected_partition_the_input_in_order(self) -> None:
        records = [
            record("traj-1"),
            record("traj-2", terms="unknown"),
            record("traj-3"),
            record("traj-4", verified=False, verdict="none"),
        ]
        result = apply_gates(records, "sft")
        self.assertEqual([item.id for item in result.accepted], ["traj-1", "traj-3"])
        self.assertEqual([item.id for item in result.rejected], ["traj-2", "traj-4"])
        self.assertEqual([item.gate for item in result.rejected[1].rejections], [POISONING_GATE])

    def test_rejection_counts_count_each_record_once_per_gate(self) -> None:
        result = apply_gates(
            [
                record("traj-1", terms="unknown", repository_license="GPL-3.0-only"),
                record("traj-2", terms="unknown"),
                record("traj-3", redacted=False),
            ],
            "sft",
        )
        self.assertEqual(
            rejection_counts(result.rejected), {"license": 1, "privacy": 1, "terms": 2}
        )

    def test_the_default_policy_is_the_strict_one(self) -> None:
        result = apply_gates([record(terms="open-weights-restricted")], "sft")
        self.assertEqual(len(result.rejected), 1)

    def test_no_records_gives_empty_results(self) -> None:
        result = apply_gates([], "preference")
        self.assertEqual((result.accepted, result.rejected), ((), ()))


class NormalizationTests(unittest.TestCase):
    def test_case_spacing_and_unicode_forms_are_ignored(self) -> None:
        self.assertEqual(normalize("  Fix   THE\tparser\n"), "fix the parser")
        self.assertEqual(normalize("\uff26ix"), "fix")

    def test_a_patch_is_reduced_to_its_changed_lines(self) -> None:
        self.assertEqual(
            normalize_patch(PATCH),
            "return text.split(',') return [part.strip() for part in text.split(',')]",
        )

    def test_the_headers_and_the_context_of_a_patch_do_not_matter(self) -> None:
        other = PATCH.replace("src/parser.py", "lib/other.py").replace(
            "@@ -1,2 +1,2 @@", "@@ -9,2 +9,2 @@"
        )
        self.assertEqual(normalize_patch(other), normalize_patch(PATCH))

    def test_shingles_are_word_windows(self) -> None:
        self.assertEqual(len(shingles("a b c d e f g", 5)), 3)
        self.assertEqual(shingles("a b c", 5), frozenset())
        self.assertEqual(shingles("a b c d e", 5), shingles("a b c d e", 5))

    def test_the_same_text_has_the_same_digest(self) -> None:
        self.assertEqual(digest(normalize("A  b")), digest(normalize("a b")))
        self.assertNotEqual(digest("a b"), digest("a c"))


class ContaminationTests(unittest.TestCase):
    def test_the_same_task_after_normalization_is_contaminated(self) -> None:
        task = record().task_text
        index = index_of(task.upper().replace(" ", "   "))
        found = contamination_gate(record(), index)
        assert found is not None
        self.assertEqual(found.gate, CONTAMINATION_GATE)
        self.assertIn("'ref-0'", found.reason)
        self.assertIn("same normalized text", found.reason)
        self.assertIn("task", found.reason)

    def test_the_same_patch_with_other_headers_is_contaminated(self) -> None:
        other = PATCH.replace("src/parser.py", "lib/other.py").replace(
            "@@ -1,2 +1,2 @@", "@@ -9,2 +9,2 @@"
        )
        found = contamination_gate(
            record(task="Something else entirely about logs."), index_of(other)
        )
        assert found is not None
        self.assertIn("patch", found.reason)
        self.assertIn("same normalized text", found.reason)

    def test_a_reference_by_hash_only_matches_the_normalized_text(self) -> None:
        task = record().task_text
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "references.jsonl"
            path.write_text(
                json.dumps({"id": "hidden-1", "sha256": digest(normalize(task))}) + "\n",
                encoding="utf-8",
            )
            index = ReferenceIndex(load_references(path))
        found = contamination_gate(record(), index)
        assert found is not None
        self.assertIn("'hidden-1'", found.reason)
        self.assertIsNone(contamination_gate(record(task="Another task, unrelated."), index))

    def test_a_small_edit_is_caught_by_the_ngram_overlap(self) -> None:
        edited = WORDS.replace("word15", "changed")
        found = contamination_gate(record(task=edited), index_of(WORDS))
        assert found is not None
        self.assertIn("5-gram overlap", found.reason)
        self.assertIn("0.81", found.reason)

    def test_a_larger_edit_falls_below_the_threshold(self) -> None:
        edited = WORDS.replace("word7", "changed").replace("word22", "changed")
        self.assertIsNone(contamination_gate(record(task=edited), index_of(WORDS)))

    def test_the_threshold_and_the_ngram_size_are_configurable(self) -> None:
        edited = WORDS.replace("word7", "changed").replace("word22", "changed")
        self.assertIsNone(contamination_gate(record(task=edited), index_of(WORDS)))
        self.assertIsNotNone(
            contamination_gate(record(task=edited), index_of(WORDS, threshold=0.6))
        )
        self.assertIsNotNone(
            contamination_gate(record(task=edited), index_of(WORDS, size=2, threshold=0.85))
        )
        self.assertIsNone(
            contamination_gate(record(task=edited), index_of(WORDS, size=2, threshold=0.9))
        )

    def test_a_short_text_is_only_compared_by_hash(self) -> None:
        self.assertIsNone(contamination_gate(record(task="Fix it"), index_of("Fix it now please")))
        self.assertIsNotNone(contamination_gate(record(task="Fix it"), index_of("fix   IT")))

    def test_unrelated_text_is_not_contaminated(self) -> None:
        self.assertIsNone(contamination_gate(record(), index_of(WORDS, "nothing in common here")))

    def test_the_best_match_is_reported_not_the_first(self) -> None:
        close = WORDS.replace("word29", "changed")
        found = contamination_gate(
            record(task=WORDS.replace("word3", "other")), index_of(close, WORDS)
        )
        assert found is not None
        self.assertIn("'ref-1'", found.reason)
        self.assertIn("0.85", found.reason)

    def test_the_index_rejects_impossible_settings(self) -> None:
        for size, threshold in ((0, 0.8), (5, 0.0), (5, 1.5)):
            with self.assertRaises(ValueError):
                ReferenceIndex([], size, threshold)

    def test_an_empty_index_matches_nothing(self) -> None:
        index = ReferenceIndex([])
        self.assertEqual(len(index), 0)
        self.assertIsNone(index.match(WORDS))


class ReferenceFileTests(unittest.TestCase):
    def load(self, text: str | bytes) -> list[ReferenceEntry]:
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "references.jsonl"
            if isinstance(text, bytes):
                path.write_bytes(text)
            else:
                path.write_text(text, encoding="utf-8")
            return load_references(path)

    def problem(self, text: str | bytes) -> str:
        with self.assertRaises(ReferenceFileError) as raised:
            self.load(text)
        return str(raised.exception)

    def test_blank_lines_are_skipped_and_both_forms_load(self) -> None:
        entries = self.load(
            json.dumps({"id": "a", "text": "Some held-out task text with enough words in it"})
            + "\n\n"
            + json.dumps({"id": "b", "sha256": "0" * 64})
            + "\n"
        )
        self.assertEqual([entry.id for entry in entries], ["a", "b"])
        self.assertEqual(entries[1].digests, frozenset({"0" * 64}))

    def test_a_line_that_is_not_json_names_its_number(self) -> None:
        self.assertIn(":2 is not valid JSON", self.problem('{"id": "a", "text": "x"}\n{oops\n'))

    def test_an_entry_needs_an_id(self) -> None:
        self.assertIn(":1 needs an object with an id", self.problem('{"text": "x"}\n'))
        self.assertIn(":1 needs an object with an id", self.problem('["x"]\n'))

    def test_an_entry_needs_exactly_one_of_text_and_hash(self) -> None:
        self.assertIn("exactly one of", self.problem('{"id": "a"}\n'))
        self.assertIn(
            "exactly one of",
            self.problem('{"id": "a", "text": "x", "sha256": "' + "0" * 64 + '"}\n'),
        )

    def test_unknown_keys_and_bad_hashes_are_refused(self) -> None:
        self.assertIn("keys that are not", self.problem('{"id": "a", "text": "x", "note": 1}\n'))
        self.assertIn("64 lowercase hex digits", self.problem('{"id": "a", "sha256": "ABC"}\n'))
        self.assertIn("not a string", self.problem('{"id": "a", "text": 5}\n'))

    def test_an_endless_line_is_refused_without_reading_it_all(self) -> None:
        text = b'{"id": "a", "text": "' + b"x" * 1_100_000 + b'"}\n'
        self.assertIn("is longer than", self.problem(text))


if __name__ == "__main__":
    unittest.main()
