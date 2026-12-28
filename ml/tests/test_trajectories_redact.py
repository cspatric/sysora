import time
import unittest
from typing import Any

from sysora_ml.privacy import find, redact_text
from sysora_ml.trajectories import (
    DEFAULT_LIMITS,
    PatternRedactor,
    RedactionError,
    RedactionReport,
    builtin_redactors,
    parse_record,
    redact_record,
    to_document,
)
from sysora_ml.trajectories.record import Message, ToolCall, Trajectory
from sysora_ml.trajectories.redact import TRUNCATION_MARKER
from test_trajectories_builders import document

PRIVATE_KEY = (
    "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXk=\nQUJDREVG\n"
    "-----END OPENSSH PRIVATE KEY-----"
)
API_KEY = "sk-abcdefghijklmnopqrstuvwxyz012345"
AWS = "AKIAABCDEFGHIJKLMNOP"
MAXIMUM_SECONDS = 5.0


def redacted(text: str) -> tuple[str, dict[str, int]]:
    return redact_text(text)


def message_at(item: Trajectory, index: int) -> Message:
    event = item.events[index]
    assert isinstance(event, Message)
    return event


def call_at(item: Trajectory, index: int) -> ToolCall:
    event = item.events[index]
    assert isinstance(event, ToolCall)
    return event


class KindTests(unittest.TestCase):
    def test_secret_shaped_tokens_are_replaced(self) -> None:
        for token in (
            API_KEY,
            AWS,
            "Bearer abcdefghijklmnopqrstuvwx",
            "ghp_" + "a" * 36,
            "xoxb-1234567890-abcdef",
        ):
            text, counts = redacted(f"header {token} trailer")
            self.assertEqual(text, "header [REDACTED:secret] trailer", token)
            self.assertEqual(counts, {"secret": 1})

    def test_a_json_jwt_is_replaced(self) -> None:
        jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dBjftJeZ4CVPmB92K27uhbUJU1p1r"
        self.assertEqual(redacted(f"t={jwt}")[0], "t=[REDACTED:secret]")

    def test_a_credential_assignment_loses_its_value(self) -> None:
        text, counts = redacted("password: hunter2hunter2 and api_key=abcdef123456")
        self.assertEqual(text, "[REDACTED:secret] and [REDACTED:secret]")
        self.assertEqual(counts, {"secret": 2})

    def test_a_private_key_block_is_removed_whole(self) -> None:
        text, counts = redacted(f"before\n{PRIVATE_KEY}\nafter")
        self.assertEqual(text, "before\n[REDACTED:private-key]\nafter")
        self.assertEqual(counts, {"private-key": 1})

    def test_an_unterminated_private_key_block_is_removed_to_the_end(self) -> None:
        text, counts = redacted("before -----BEGIN PRIVATE KEY-----\nAAAA\nBBBB")
        self.assertEqual(text, "before [REDACTED:private-key]")
        self.assertEqual(counts, {"private-key": 1})

    def test_two_private_key_blocks_are_both_removed(self) -> None:
        text, counts = redacted(f"{PRIVATE_KEY} and {PRIVATE_KEY.replace('OPENSSH', 'RSA')}")
        self.assertEqual(text, "[REDACTED:private-key] and [REDACTED:private-key]")
        self.assertEqual(counts, {"private-key": 2})

    def test_email_addresses_are_replaced(self) -> None:
        text, counts = redacted("from first.last+tag@mail.example.org to b@example.net.")
        self.assertEqual(text, "from [REDACTED:email] to [REDACTED:email].")
        self.assertEqual(counts, {"email": 2})

    def test_addresses_outside_the_documentation_ranges_are_replaced(self) -> None:
        text, counts = redacted("a 10.0.0.1 b 100.64.8.8 c fc00:1234::8888 d fe80::1")
        placeholder = "[REDACTED:ip-address]"
        self.assertEqual(text, f"a {placeholder} b {placeholder} c {placeholder} d {placeholder}")
        self.assertEqual(counts, {"ip-address": 4})

    def test_documentation_loopback_and_unspecified_addresses_stay(self) -> None:
        text = "192.0.2.1 198.51.100.99 203.0.113.0 127.0.0.1 0.0.0.0 2001:db8::1 ::1 ::"
        self.assertEqual(redacted(text), (text, {}))

    def test_things_that_only_look_like_addresses_stay(self) -> None:
        text = "version 1.2.3.4.5 and 999.1.1.1 and 12:30:45 and aa:bb:cc:dd:ee:ff and 1.2.3"
        self.assertEqual(redacted(text), (text, {}))

    def test_home_directories_are_replaced_but_not_the_rest_of_the_path(self) -> None:
        text, counts = redacted(
            "open /home/alice/project/a.py and /Users/bob/x and C:\\Users\\carol\\y"
        )
        placeholder = "[REDACTED:home-path]"
        self.assertEqual(
            text,
            f"open {placeholder}/project/a.py and {placeholder}/x and {placeholder}\\y",
        )
        self.assertEqual(counts, {"home-path": 3})

    def test_paths_that_only_contain_the_word_home_stay(self) -> None:
        text = "/usr/home/data /var/home /srv/home/x ./home/alice relative/home/alice"
        self.assertEqual(redacted(text), (text, {}))

    def test_a_placeholder_is_never_matched_again(self) -> None:
        once, first = redacted(
            f"{API_KEY} a@example.org 10.1.1.1 /home/x {PRIVATE_KEY} password: abcdefgh1"
        )
        twice, second = redacted(once)
        self.assertEqual(once, twice)
        self.assertEqual(second, {})
        self.assertGreater(sum(first.values()), 4)

    def test_overlapping_findings_are_counted_once_and_the_earliest_wins(self) -> None:
        text, counts = redacted(
            "-----BEGIN PRIVATE KEY-----\nmail@example.org 10.0.0.1\n-----END PRIVATE KEY-----"
        )
        self.assertEqual(counts, {"private-key": 1})
        self.assertEqual(text, "[REDACTED:private-key]")
        self.assertEqual(len(find("mail@example.org")), 1)

    def test_text_without_findings_is_returned_unchanged(self) -> None:
        text = "def add(a, b):\n    return a + b\n"
        self.assertIs(redacted(text)[0], text)


class LinearTimeTests(unittest.TestCase):
    def timed(self, text: str) -> float:
        started = time.perf_counter()
        redact_text(text)
        return time.perf_counter() - started

    def test_hostile_inputs_finish_quickly(self) -> None:
        size = 200_000
        hostile = {
            "no at sign": "a" * size,
            "only at signs": "@" * size,
            "dotted local part": "a." * (size // 2) + "@x",
            "colons": ":" * size,
            "hex and colons": "ab:" * (size // 3),
            "dots and digits": "1." * (size // 2),
            "four digit groups": "1.2.3." * (size // 6),
            "sk prefix": "sk-" + "a" * size,
            "bearer": "Bearer " + "a" * size,
            "unterminated keys": "-----BEGIN PRIVATE KEY-----" * 5_000,
            "begin without end": ("-----BEGIN RSA PRIVATE KEY-----\nx\n" * 3_000),
            "slashes": "/home/" * (size // 6),
            "password": "password:" + " " * size + "x",
            "equals": "secret=" * (size // 7),
        }
        for name, text in hostile.items():
            self.assertLess(self.timed(text), MAXIMUM_SECONDS, name)


class RecordTests(unittest.TestCase):
    def dirty(self) -> dict[str, Any]:
        item = document(redacted=False)
        item["events"][1]["content"] = (
            f"Mail alice@example.org about /home/alice/app using {API_KEY}"
        )
        item["events"][2]["arguments"] = {
            "path": "/home/alice/app/config",
            "nested": ["10.9.8.7", {"host": "10.9.8.7"}],
            "/home/alice/key": "value",
        }
        item["events"][4]["excerpt"] = f"token={AWS}\n{PRIVATE_KEY}"
        item["outputs"]["final_answer"] = "Contact bob@example.net"
        item["outputs"]["patches"][0]["diff"] += "+    host = '172.16.0.4'\n"
        item["provenance"]["producer"]["model"] = "model"
        return item

    def test_every_string_of_a_trajectory_is_cleaned(self) -> None:
        original = parse_record(self.dirty(), DEFAULT_LIMITS)
        clean, counts, truncated = redact_record(original)
        text = str(to_document(clean))
        for leaked in (
            "alice",
            "bob@",
            "10.9.8.7",
            "172.16.0.4",
            API_KEY,
            AWS,
            "OPENSSH PRIVATE KEY",
        ):
            self.assertNotIn(leaked, text, leaked)
        self.assertEqual(truncated, 0)
        self.assertEqual(
            counts,
            {"email": 2, "home-path": 3, "secret": 2, "ip-address": 3, "private-key": 1},
        )

    def test_the_note_says_that_redaction_ran_and_what_it_replaced(self) -> None:
        clean, counts, _ = redact_record(parse_record(self.dirty(), DEFAULT_LIMITS))
        self.assertTrue(clean.redaction.applied)
        self.assertEqual(dict(clean.redaction.replacements), counts)

    def test_running_twice_replaces_nothing_more_and_keeps_the_count(self) -> None:
        first, counts, _ = redact_record(parse_record(self.dirty(), DEFAULT_LIMITS))
        second, again, _ = redact_record(first)
        self.assertEqual(again, {})
        self.assertEqual(second, first)
        self.assertEqual(dict(second.redaction.replacements), counts)

    def test_earlier_counts_are_added_to_new_ones(self) -> None:
        item = document(redacted=True, replacements={"email": 5})
        item["events"][1]["content"] = "reach me at who@example.org"
        clean, counts, _ = redact_record(parse_record(item, DEFAULT_LIMITS))
        self.assertEqual(counts, {"email": 1})
        self.assertEqual(dict(clean.redaction.replacements), {"email": 6})

    def test_the_result_is_validated_again(self) -> None:
        item = document(redacted=False)
        clean, _, _ = redact_record(parse_record(item, DEFAULT_LIMITS))
        self.assertEqual(to_document(clean)["id"], "traj-1")

    def test_a_clean_trajectory_only_gains_the_note(self) -> None:
        original = parse_record(document(redacted=False), DEFAULT_LIMITS)
        clean, counts, truncated = redact_record(original)
        self.assertEqual((counts, truncated), ({}, 0))
        self.assertEqual(clean.events, original.events)
        self.assertTrue(clean.redaction.applied)

    def test_keys_that_collide_after_redaction_are_kept_apart(self) -> None:
        item = document(redacted=False)
        item["events"][2]["arguments"] = {"/home/a/x": 1, "/home/b/x": 2}
        clean, _, _ = redact_record(parse_record(item, DEFAULT_LIMITS))
        self.assertEqual(
            sorted(call_at(clean, 2).arguments),
            ["[REDACTED:home-path]/x", "[REDACTED:home-path]/x#2"],
        )

    def test_a_field_longer_than_the_scan_cap_is_cut_and_counted(self) -> None:
        item = document(redacted=False)
        item["events"][1]["content"] = "x" * 300 + f" {API_KEY}"
        clean, counts, truncated = redact_record(parse_record(item, DEFAULT_LIMITS), max_scan=300)
        content = message_at(clean, 1).content
        self.assertEqual(content, "x" * 300 + TRUNCATION_MARKER)
        self.assertEqual(truncated, 1)
        self.assertEqual(counts, {})

    def test_the_scan_cap_cannot_be_smaller_than_an_identifier_or_a_hash(self) -> None:
        with self.assertRaises(ValueError):
            redact_record(parse_record(document(), DEFAULT_LIMITS), max_scan=63)

    def test_a_custom_redactor_can_be_added_through_the_protocol(self) -> None:
        class Word:
            kind = "word"

            def redact(self, text: str) -> tuple[str, int]:
                return text.replace("swordfish", "[REDACTED:word]"), text.count("swordfish")

        item = document(redacted=False, task="The word swordfish and swordfish again")
        clean, counts, _ = redact_record(
            parse_record(item, DEFAULT_LIMITS), [Word(), *builtin_redactors()]
        )
        self.assertEqual(
            message_at(clean, 1).content, "The word [REDACTED:word] and [REDACTED:word] again"
        )
        self.assertEqual(counts, {"word": 2})
        self.assertEqual(dict(clean.redaction.replacements), {"word": 2})

    def test_a_redactor_that_breaks_an_identifier_is_an_error_naming_the_trajectory(self) -> None:
        item = document("traj-9", redacted=False)
        item["identity"]["task_id"] = "10.1.2.3"
        with self.assertRaises(RedactionError) as raised:
            redact_record(parse_record(item, DEFAULT_LIMITS))
        self.assertIn("trajectory 'traj-9' is not valid after redaction", str(raised.exception))

    def test_structural_keys_are_left_alone(self) -> None:
        class Everything:
            kind = "everything"

            def redact(self, text: str) -> tuple[str, int]:
                return text, 0

        clean, _, _ = redact_record(
            parse_record(document(redacted=False), DEFAULT_LIMITS), [Everything()]
        )
        self.assertEqual(
            set(to_document(clean)), set(to_document(parse_record(document(), DEFAULT_LIMITS)))
        )

    def test_only_the_given_redactors_run(self) -> None:
        item = document(redacted=False, task="mail a@example.org at /home/u/x")
        clean, counts, _ = redact_record(
            parse_record(item, DEFAULT_LIMITS), [PatternRedactor("email")]
        )
        self.assertEqual(counts, {"email": 1})
        self.assertIn("/home/u/x", message_at(clean, 1).content)

    def test_the_built_in_set_covers_every_kind(self) -> None:
        self.assertEqual(
            {redactor.kind for redactor in builtin_redactors()},
            {"secret", "private-key", "email", "ip-address", "home-path"},
        )

    def test_the_report_adds_up(self) -> None:
        report = RedactionReport()
        report.add({"email": 2}, 0)
        report.add({}, 0)
        report.add({"email": 1, "secret": 1}, 2)
        self.assertEqual(
            (report.records, report.records_changed, report.truncated_fields), (3, 2, 2)
        )
        self.assertEqual(report.replacements, {"email": 3, "secret": 1})
        self.assertEqual(report.total, 4)


if __name__ == "__main__":
    unittest.main()
