import contextlib
import copy
import io
import tempfile
import tomllib
import unittest
from pathlib import Path
from typing import Any

from sysora_ml.cards import parse_document, read_document, render_card
from sysora_ml.cards.model import TraceCard, TrajectoryCard, UnreadableCardError
from sysora_ml.cards.parse import MAXIMUM_CARD_BYTES
from sysora_ml.cli import main
from sysora_ml.provenance import DOMAINS
from sysora_ml.training.command import DOMAINS as TRAINING_DOMAINS

FIXTURES = Path(__file__).parent / "fixtures" / "cards"


def load(name: str) -> dict[str, Any]:
    return tomllib.loads((FIXTURES / f"{name}.toml").read_text(encoding="utf-8"))


def problems_of(document: dict[str, Any]) -> list[str]:
    return parse_document(document)[1]


def invoke(arguments: list[str]) -> tuple[int, str, str]:
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = main(arguments)
    return code, out.getvalue(), err.getvalue()


class FixtureTests(unittest.TestCase):
    def test_the_example_cards_are_valid(self) -> None:
        for name, kind in (("traces", TraceCard), ("trajectories", TrajectoryCard)):
            card, problems = parse_document(load(name))
            self.assertEqual(problems, [], name)
            self.assertIsInstance(card, kind)

    def test_the_example_cards_render_what_they_declare(self) -> None:
        traces = parse_document(load("traces"))[0]
        assert traces is not None
        text = render_card(traces)
        for expected in (
            "# example-lab-traces 0.1.0",
            "| Interval | 10000 ms |",
            "| memory_leak | memory | 2 |",
            "## Known gaps",
            "`memory-leak-1`, `cpu-burn-1`, `none-1`",
        ):
            self.assertIn(expected, text)
        trajectories = parse_document(load("trajectories"))[0]
        assert trajectories is not None
        text = render_card(trajectories)
        for expected in (
            "| scripted-generator | none | operator-own |",
            "| repo-b | MIT | 3 |",
            "| email | 2 |",
            "The export was reviewed by a person.",
            "Seed: 7.",
        ):
            self.assertIn(expected, text)

    def test_rendering_is_deterministic(self) -> None:
        card = parse_document(load("traces"))[0]
        assert card is not None
        self.assertEqual(render_card(card), render_card(card))

    def test_the_domains_match_the_ones_that_training_accepts(self) -> None:
        self.assertEqual(DOMAINS, TRAINING_DOMAINS)


class StructureTests(unittest.TestCase):
    def test_every_required_field_is_named_when_it_is_missing(self) -> None:
        for key in (
            "name",
            "version",
            "created",
            "description",
            "license",
            "privacy",
            "known_gaps",
        ):
            document = load("traces")
            del document[key]
            self.assertIn(f"{key} is required", problems_of(document), key)
        document = load("traces")
        del document["recording"]["interval_ms"]
        self.assertIn("recording.interval_ms is required", problems_of(document))

    def test_unknown_keys_are_rejected_at_every_level(self) -> None:
        document = load("traces")
        document["extra"] = 1
        document["recording"]["extra"] = 1
        document["fault"][0]["extra"] = 1
        document["splits"]["train"]["extra"] = 1
        found = problems_of(document)
        for name in ("extra", "recording.extra", "fault[0].extra", "splits.train.extra"):
            self.assertIn(f"{name} is not a known key", found)

    def test_a_key_of_the_other_kind_is_unknown(self) -> None:
        document = load("traces")
        document["purpose"] = "sft"
        self.assertIn("purpose is not a known key", problems_of(document))

    def test_the_schema_must_be_the_supported_one(self) -> None:
        document = load("traces")
        document["schema"] = 2
        self.assertEqual(problems_of(document)[0], "schema is 2, and this validator reads schema 1")

    def test_the_kind_must_be_known(self) -> None:
        document = load("traces")
        document["kind"] = "models"
        self.assertIn("kind must be one of traces, trajectories", problems_of(document))

    def test_known_gaps_cannot_be_empty_or_missing(self) -> None:
        for name in ("traces", "trajectories"):
            document = load(name)
            document["known_gaps"] = []
            self.assertIn("known_gaps must not be empty", problems_of(document), name)
            document["known_gaps"] = ["", "x"]
            self.assertTrue(problems_of(document), name)

    def test_counts_must_be_non_negative_integers(self) -> None:
        document = load("trajectories")
        document["generator"][0]["trajectories"] = -1
        self.assertIn("generator[0].trajectories must be at least 0", problems_of(document))
        document = load("trajectories")
        document["trajectories"] = 6.5
        self.assertIn("trajectories must be an integer", problems_of(document))
        document = load("trajectories")
        document["trajectories"] = True
        self.assertIn("trajectories must be an integer", problems_of(document))

    def test_dates_must_be_iso(self) -> None:
        document = load("traces")
        document["created"] = "18/12/2026"
        self.assertIn("created must be an ISO date such as 2026-12-18", problems_of(document))
        document["created"] = "2026-12-18"
        self.assertEqual(problems_of(document), [])
        document["created"] = "2026-13-40"
        self.assertTrue(problems_of(document))

    def test_the_recording_period_cannot_end_before_it_starts(self) -> None:
        document = load("traces")
        document["recording"]["to"] = document["recording"]["from"].replace(year=2025)
        self.assertIn("recording.to is before recording.from", problems_of(document))

    def test_a_recorded_dataset_needs_its_period_and_hosts(self) -> None:
        document = load("traces")
        del document["recording"]["from"]
        self.assertIn(
            "recording.from and recording.to are required unless the source is synthetic",
            problems_of(document),
        )
        document = load("traces")
        del document["host_class"]
        self.assertIn(
            "host_class needs at least one entry unless the source is synthetic",
            problems_of(document),
        )


class LicenseTests(unittest.TestCase):
    def test_spdx_expressions_and_license_refs_are_accepted(self) -> None:
        for text in (
            "MIT",
            "Apache-2.0 OR MIT",
            "LicenseRef-lab-terms",
            "GPL-2.0+ WITH Classpath-exception-2.0",
        ):
            document = load("traces")
            document["license"] = text
            self.assertEqual(problems_of(document), [], text)

    def test_text_that_is_not_a_license_is_refused(self) -> None:
        for text in ("free to use", "MIT AND", "", "Apache 2.0", "MIT/Apache-2.0"):
            document = load("traces")
            document["license"] = text
            self.assertTrue(problems_of(document), text)

    def test_the_license_of_a_repository_is_checked_too(self) -> None:
        document = load("trajectories")
        document["repository"][0]["license"] = "see the repository"
        self.assertIn(
            "repository[0].license must be an SPDX license expression or a LicenseRef-* identifier",
            problems_of(document),
        )


class MemberTests(unittest.TestCase):
    def test_run_count_must_match_the_list(self) -> None:
        document = load("traces")
        document["run_count"] = 7
        self.assertIn("run_count is 7, and runs lists 6", problems_of(document))

    def test_splits_cannot_overlap(self) -> None:
        document = load("traces")
        document["splits"]["test"]["runs"].append("memory-leak-1")
        found = problems_of(document)
        self.assertIn("runs in more than one split: 'memory-leak-1' (train, test)", found)

    def test_splits_must_name_declared_runs_only(self) -> None:
        document = load("traces")
        document["splits"]["test"]["runs"].append("ghost")
        self.assertIn("split test names runs that are not declared: 'ghost'", problems_of(document))

    def test_every_run_must_be_in_a_split(self) -> None:
        document = load("traces")
        document["splits"]["test"]["runs"].remove("none-2")
        self.assertIn("runs in no split: 'none-2'", problems_of(document))

    def test_a_split_name_must_be_plain(self) -> None:
        document = load("traces")
        document["splits"]["Bad Name"] = {"runs": []}
        self.assertTrue(any("not a valid split name" in item for item in problems_of(document)))

    def test_a_run_name_cannot_be_a_path(self) -> None:
        document = load("traces")
        document["runs"][0] = "../escape"
        self.assertTrue(any("not a plain name" in item for item in problems_of(document)))

    def test_faults_must_be_accounted_for(self) -> None:
        document = load("traces")
        document["fault_free_runs"] = ["none-1"]
        self.assertIn(
            "runs with neither a fault nor fault_free_runs: 'none-2'", problems_of(document)
        )
        document = load("traces")
        document["fault"][0]["runs"].append("none-1")
        self.assertIn("runs both injected and fault free: 'none-1'", problems_of(document))
        document = load("traces")
        document["fault"][0]["runs"].append("ghost")
        self.assertIn(
            "fault 'memory_leak' names runs that are not members: 'ghost'", problems_of(document)
        )

    def test_a_fault_needs_a_known_domain_and_a_unique_mechanism(self) -> None:
        document = load("traces")
        document["fault"][0]["domain"] = "io"
        self.assertTrue(
            any("fault[0].domain must be one of" in item for item in problems_of(document))
        )
        document = load("traces")
        document["fault"][1]["mechanism"] = "memory_leak"
        self.assertIn("fault repeats a mechanism: 'memory_leak'", problems_of(document))

    def test_trajectory_counts_must_add_up(self) -> None:
        document = load("trajectories")
        document["trajectories"] = 7
        found = problems_of(document)
        self.assertIn("generator trajectories add up to 6, and trajectories is 7", found)
        self.assertIn("split trajectories add up to 6, and trajectories is 7", found)
        document = load("trajectories")
        document["repository"][0]["trajectories"] = 5
        self.assertIn(
            "repository trajectories add up to more than trajectories, which is 6",
            problems_of(document),
        )

    def test_a_repository_or_incident_cannot_be_in_two_splits(self) -> None:
        document = load("trajectories")
        document["splits"]["held_out"]["repositories"].append("repo-a")
        document["splits"]["held_out"]["incidents"].append("incident-1")
        found = problems_of(document)
        self.assertIn("repositories in more than one split: 'repo-a' (train, held_out)", found)
        self.assertIn("incidents in more than one split: 'incident-1' (train, held_out)", found)

    def test_splits_cover_only_declared_groups(self) -> None:
        document = load("trajectories")
        document["splits"]["train"]["repositories"].append("repo-z")
        document["splits"]["train"]["incidents"].append("incident-z")
        found = problems_of(document)
        self.assertIn("split train names repositories that are not declared: 'repo-z'", found)
        self.assertIn("split train names incidents that are not declared: 'incident-z'", found)

    def test_a_repository_left_out_of_every_split_is_named(self) -> None:
        document = load("trajectories")
        document["splits"]["held_out"]["repositories"] = []
        self.assertIn("repositories in no split: 'repo-b'", problems_of(document))

    def test_duplicate_ids_are_refused(self) -> None:
        document = load("trajectories")
        document["repository"][1]["id"] = "repo-a"
        document["incident"][1]["id"] = "incident-1"
        found = problems_of(document)
        self.assertIn("repository repeats an id: 'repo-a'", found)
        self.assertIn("incident repeats an id: 'incident-1'", found)

    def test_incidents_must_come_from_the_declared_source(self) -> None:
        document = load("trajectories")
        document["incident"][0]["source"] = "real"
        self.assertIn(
            "incidents whose source is not synthetic: 'incident-1'", problems_of(document)
        )
        document["source"] = "mixed"
        self.assertEqual(problems_of(document), [])


class SourceTests(unittest.TestCase):
    def test_a_synthetic_dataset_needs_a_generator_and_a_seed(self) -> None:
        document = load("trajectories")
        del document["synthetic"]
        self.assertIn("synthetic is required when source is synthetic", problems_of(document))
        document = load("trajectories")
        del document["synthetic"]["seed"]
        self.assertIn("synthetic.seed is required", problems_of(document))
        document = load("trajectories")
        document["synthetic"]["seed"] = -1
        self.assertIn("synthetic.seed must be at least 0", problems_of(document))

    def test_a_recorded_dataset_cannot_claim_a_generator(self) -> None:
        document = load("traces")
        document["synthetic"] = {"generator": "a script", "seed": 1}
        self.assertIn("synthetic cannot be given when source is lab", problems_of(document))

    def test_a_fully_synthetic_trace_dataset_has_no_period_and_no_host(self) -> None:
        document = load("traces")
        document["source"] = "synthetic"
        document["synthetic"] = {
            "generator": "A seeded random walk with injected ramps.",
            "seed": 3,
        }
        del document["recording"]["from"]
        del document["recording"]["to"]
        del document["host_class"]
        self.assertEqual(problems_of(document), [])
        card = parse_document(document)[0]
        assert isinstance(card, TraceCard)
        self.assertIsNotNone(card.common.synthetic)
        self.assertIn("Seed: 3.", render_card(card))

    def test_a_dataset_of_several_hosts_and_faults_is_expressible(self) -> None:
        document = load("traces")
        document["host_class"].append(
            {"name": "bare-metal", "count": 3, "description": "Three machines of one model."}
        )
        document["fault"].append(
            {"mechanism": "io_saturation", "domain": "storage", "runs": ["none-1", "none-2"]}
        )
        document["fault_free_runs"] = []
        self.assertEqual(problems_of(document), [])


class TrainingRequirementTests(unittest.TestCase):
    def test_a_training_dataset_must_apply_every_gate(self) -> None:
        for gate in ("terms", "license", "poisoning", "privacy"):
            document = load("trajectories")
            document["gates"][gate] = False
            self.assertIn(f"a sft dataset must apply the {gate} gate", problems_of(document), gate)

    def test_an_analysis_dataset_may_skip_them(self) -> None:
        document = load("trajectories")
        document["purpose"] = "analysis"
        for gate in ("terms", "license", "poisoning", "privacy"):
            document["gates"][gate] = False
        document["redaction"]["reviewed"] = False
        self.assertEqual(problems_of(document), [])

    def test_the_redaction_must_have_been_reviewed(self) -> None:
        document = load("trajectories")
        document["redaction"]["reviewed"] = False
        self.assertIn(
            "a training dataset needs redaction.reviewed to be true", problems_of(document)
        )

    def test_every_kind_of_redaction_needs_a_count(self) -> None:
        document = load("trajectories")
        del document["redaction"]["replacements"]["email"]
        self.assertTrue(
            any("must give a count, which can be 0, for: email" in i for i in problems_of(document))
        )

    def test_generators_that_forbid_training_are_refused(self) -> None:
        for terms in ("hosted-forbids-training", "unknown"):
            document = load("trajectories")
            document["generator"][0]["terms"] = terms
            found = problems_of(document)
            self.assertIn(
                f"generator 'scripted-generator' has the terms {terms}, which never enter training",
                found,
            )

    def test_restricted_terms_need_an_explicit_opt_in(self) -> None:
        document = load("trajectories")
        document["generator"][0]["terms"] = "open-weights-restricted"
        self.assertTrue(
            any("allow_restricted_terms is not true" in item for item in problems_of(document))
        )
        document["gates"]["allow_restricted_terms"] = True
        self.assertEqual(problems_of(document), [])

    def test_repositories_must_be_permissive_for_training(self) -> None:
        document = load("trajectories")
        document["repository"][1]["license"] = "GPL-3.0-only"
        self.assertIn(
            "repository 'repo-b' has the license 'GPL-3.0-only', which is not permissive",
            problems_of(document),
        )

    def test_contamination_needs_its_lists(self) -> None:
        document = load("trajectories")
        document["gates"]["contamination_references"] = []
        self.assertIn(
            "gates.contamination_references must describe the lists that were checked",
            problems_of(document),
        )
        document = load("trajectories")
        document["gates"]["contamination"] = False
        self.assertIn(
            "gates.contamination_references is given while gates.contamination is false",
            problems_of(document),
        )

    def test_a_card_needs_something_to_group_by(self) -> None:
        document = load("trajectories")
        document["repository"] = []
        document["incident"] = []
        document["splits"]["train"].update({"repositories": [], "incidents": []})
        document["splits"]["held_out"].update({"repositories": [], "incidents": []})
        self.assertTrue(
            any("at least one repository or incident" in item for item in problems_of(document))
        )


class PrivacyScanTests(unittest.TestCase):
    def test_free_text_with_private_data_fails_the_card(self) -> None:
        cases = {
            "an e-mail address": "Contact alice@example.org for the data.",
            "an absolute home path": "Recorded under /home/alice/lab.",
            "an IP address outside the documentation ranges": (
                "Recorded on 10.1.2.3 and 100.64.8.8."
            ),
            "a secret-looking token": "The token is sk-abcdefghijklmnopqrstuvwx0123.",
            "a private key block": (
                "-----BEGIN RSA PRIVATE KEY-----\nAAAA\n-----END RSA PRIVATE KEY-----"
            ),
        }
        for label, text in cases.items():
            document = load("traces")
            document["description"] = text
            found = problems_of(document)
            self.assertTrue(any(f"description contains {label}" in item for item in found), label)

    def test_a_macos_home_path_fails_too(self) -> None:
        document = load("traces")
        document["known_gaps"][0] = "Copied from /Users/bob/Desktop."
        self.assertIn("known_gaps[0] contains an absolute home path", problems_of(document))

    def test_every_string_is_scanned_wherever_it_is(self) -> None:
        document = load("trajectories")
        document["generator"][0]["terms_note"] = "Asked bob@example.com"
        document["gates"]["contamination_references"][0] = "list on 203.0.114.9"
        found = problems_of(document)
        self.assertIn("generator[0].terms_note contains an e-mail address", found)
        self.assertIn(
            "gates.contamination_references[0] contains "
            "an IP address outside the documentation ranges",
            found,
        )

    def test_the_documentation_ranges_and_loopback_are_allowed(self) -> None:
        document = load("traces")
        document["description"] = (
            "Hosts 192.0.2.10, 198.51.100.7 and 203.0.113.250, loopback 127.0.0.1, "
            "and the wildcard 0.0.0.0."
        )
        self.assertEqual(problems_of(document), [])

    def test_the_problem_names_the_field_and_never_the_value(self) -> None:
        document = load("traces")
        document["description"] = "mail carol-secret-name@example.org"
        found = " ".join(problems_of(document))
        self.assertIn("description", found)
        self.assertNotIn("carol", found)

    def test_a_key_that_looks_like_an_address_is_not_echoed(self) -> None:
        document = load("traces")
        document["dave@example.org"] = 1
        found = " ".join(problems_of(document))
        self.assertNotIn("dave", found)
        self.assertIn("<key> is not a known key", found)

    def test_repeated_findings_are_counted_once_per_field(self) -> None:
        document = load("traces")
        document["description"] = "a@example.org b@example.org"
        self.assertIn("description contains an e-mail address (2 times)", problems_of(document))


class CommandTests(unittest.TestCase):
    def write(self, text: str) -> Path:
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        path = Path(directory.name) / "card.toml"
        path.write_text(text, encoding="utf-8")
        return path

    def test_a_valid_card_exits_zero(self) -> None:
        code, out, err = invoke(["card", "validate", str(FIXTURES / "traces.toml")])
        self.assertEqual((code, err), (0, ""))
        self.assertTrue(out.endswith("traces.toml: ok\n"))

    def test_problems_are_listed_one_per_line_with_exit_one(self) -> None:
        text = (FIXTURES / "traces.toml").read_text(encoding="utf-8")
        path = self.write(
            text.replace("run_count = 6", "run_count = 9").replace(
                'runs = ["memory-leak-2", "cpu-burn-2", "none-2"]',
                'runs = ["memory-leak-2", "cpu-burn-2", "none-2", "none-1"]',
            )
        )
        code, out, err = invoke(["card", "validate", str(path)])
        self.assertEqual((code, err), (1, ""))
        lines = out.splitlines()
        self.assertEqual(len(lines), 2)
        self.assertTrue(all(line.startswith(f"{path}: ") for line in lines))
        self.assertIn("run_count is 9, and runs lists 6", out)
        self.assertIn("runs in more than one split: 'none-1' (train, test)", out)

    def test_an_unknown_key_is_a_problem_on_its_own_line(self) -> None:
        text = (FIXTURES / "traces.toml").read_text(encoding="utf-8")
        path = self.write(
            text.replace(
                '[[fault]]\nmechanism = "cpu_burn"', '[[fault]]\nmechanism = "cpu_burn"\nextra = 1'
            )
        )
        code, out, _ = invoke(["card", "validate", str(path)])
        self.assertEqual(code, 1)
        self.assertEqual(out, f"{path}: fault[1].extra is not a known key\n")

    def test_an_unreadable_card_exits_two(self) -> None:
        for path in (self.write("not = [valid"), Path("/nonexistent/card.toml")):
            code, out, err = invoke(["card", "validate", str(path)])
            self.assertEqual(code, 2)
            self.assertEqual(out, "")
            self.assertTrue(err.startswith("error: "))

    def test_a_card_that_is_not_utf8_exits_two(self) -> None:
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        path = Path(directory.name) / "card.toml"
        path.write_bytes(b'name = "\xff\xfe"\n')
        code, _, err = invoke(["card", "validate", str(path)])
        self.assertEqual(code, 2)
        self.assertIn("not UTF-8", err)

    def test_a_card_larger_than_the_limit_is_unreadable(self) -> None:
        path = self.write("a = 1\n" + "# " + "x" * MAXIMUM_CARD_BYTES + "\n")
        with self.assertRaises(UnreadableCardError):
            read_document(path)

    def test_a_deeply_nested_card_is_unreadable_and_not_a_crash(self) -> None:
        path = self.write("a = " + "[" * 5000 + "]" * 5000 + "\n")
        code, _, err = invoke(["card", "validate", str(path)])
        self.assertEqual(code, 2)
        self.assertTrue(err.startswith("error: "))

    def test_render_prints_markdown_for_a_valid_card(self) -> None:
        code, out, err = invoke(["card", "render", str(FIXTURES / "trajectories.toml")])
        self.assertEqual((code, err), (0, ""))
        self.assertTrue(out.startswith("# example-coder-trajectories 0.1.0\n"))

    def test_render_refuses_an_invalid_card(self) -> None:
        text = (FIXTURES / "traces.toml").read_text(encoding="utf-8")
        path = self.write(text.replace("run_count = 6", "run_count = 9"))
        code, out, err = invoke(["card", "render", str(path)])
        self.assertEqual((code, out), (1, ""))
        self.assertIn("run_count is 9", err)

    def test_the_command_needs_a_subcommand(self) -> None:
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as raised:
            main(["card"])
        self.assertEqual(raised.exception.code, 2)

    def test_the_cards_are_not_changed_by_validation(self) -> None:
        document = load("traces")
        before = copy.deepcopy(document)
        parse_document(document)
        self.assertEqual(document, before)


if __name__ == "__main__":
    unittest.main()
