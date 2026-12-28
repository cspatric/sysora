import json
import unittest

from sysora_ml.evaluation import Fault, Timeline
from sysora_ml.evaluation.detectors import CATALOG, INTERFACE_ONLY
from sysora_ml.evaluation.reasoner import (
    NOT_RUN,
    Diagnosis,
    DumpConfig,
    Judgement,
    build_prompt,
    diagnose_run,
    parse_diagnosis,
    render_dump,
    score_judgements,
)
from tracekit import START, build, gauge, steady

SECOND = 1_000


def fault(
    identifier: str, mechanism: str, entities: tuple[str, ...] = (), onset: int = 100
) -> Fault:
    return Fault(
        identifier,
        mechanism,
        START + onset * SECOND,
        START + (onset + 40) * SECOND,
        10 * SECOND,
        20 * SECOND,
        frozenset({"memory"}),
        entities,
    )


def reply(mechanisms: list[str], culprit: str | None = None, undetermined: bool = False) -> str:
    return json.dumps({"mechanisms": mechanisms, "culprit": culprit, "undetermined": undetermined})


class Scripted:
    def __init__(self, *replies: str) -> None:
        self.replies = list(replies)
        self.prompts: list[str] = []

    def diagnose(self, prompt: str) -> str:
        self.prompts.append(prompt)
        return self.replies.pop(0)


class DumpTests(unittest.TestCase):
    def setUp(self) -> None:
        self.trace = build(
            {
                gauge("mem.used_percent", 0): steady(300, 40.0),
                gauge("cpu.usage_percent", 1): steady(300, 20.0),
            }
        )

    def test_the_dump_is_deterministic_and_lists_every_series_in_order(self) -> None:
        first = render_dump(self.trace, START, START + 299 * SECOND)
        self.assertEqual(first, render_dump(self.trace, START, START + 299 * SECOND))
        lines = first.splitlines()
        self.assertTrue(lines[0].startswith("# 300 samples, one every 1000 ms"))
        self.assertTrue(lines[1].startswith("cpu.usage_percent [percent, gauge]:"))
        self.assertTrue(lines[2].startswith("mem.used_percent [percent, gauge]:"))

    def test_each_series_is_thinned_to_the_point_limit(self) -> None:
        dump = render_dump(self.trace, START, START + 299 * SECOND, DumpConfig(points=10))
        self.assertEqual(len(dump.splitlines()[1].split(": ")[1].split()), 10)

    def test_only_the_window_is_dumped(self) -> None:
        dump = render_dump(self.trace, START + 100 * SECOND, START + 109 * SECOND)
        self.assertTrue(dump.startswith("# 10 samples"))

    def test_the_size_limit_cuts_whole_series_and_says_so(self) -> None:
        dump = render_dump(self.trace, START, START + 299 * SECOND, DumpConfig(max_chars=200))
        self.assertLessEqual(len(dump), 200 + 80)
        self.assertIn("series omitted to fit the size limit", dump)
        limited = render_dump(self.trace, START, START + 299 * SECOND, DumpConfig(max_series=1))
        self.assertIn("# 1 series omitted", limited)

    def test_the_prompt_names_the_classes_and_asks_for_json(self) -> None:
        prompt = build_prompt("# dump\n", ["memory_growth", "cpu_saturation"])
        self.assertIn("Mechanism classes: cpu_saturation, memory_growth", prompt)
        self.assertIn("one JSON object", prompt)
        self.assertTrue(prompt.endswith("# dump\n"))

    def test_the_config_is_checked(self) -> None:
        with self.assertRaises(ValueError):
            DumpConfig(points=1)


class ParseTests(unittest.TestCase):
    def test_a_good_reply_is_read_with_text_around_it(self) -> None:
        text = "Here you go:\n```json\n" + reply(["Memory_Growth", " cpu "], " db ") + "\n```"
        self.assertEqual(parse_diagnosis(text), Diagnosis(("memory_growth", "cpu"), "db", False))

    def test_an_undetermined_reply_may_have_no_mechanism(self) -> None:
        self.assertEqual(parse_diagnosis(reply([], None, True)), Diagnosis((), None, True))

    def test_unusable_replies_are_none_and_not_guesses(self) -> None:
        for text in (
            "",
            "I think it is memory",
            "{broken",
            "[1, 2]",
            reply([]),
            json.dumps({"mechanisms": "memory"}),
            json.dumps({"mechanisms": [1]}),
            json.dumps({"mechanisms": ["a"], "culprit": 3}),
            json.dumps({"mechanisms": ["a"], "undetermined": "no"}),
            json.dumps({"mechanisms": ["x"] * 21}),
        ):
            self.assertIsNone(parse_diagnosis(text), text)


class ScoringTests(unittest.TestCase):
    def test_top_one_top_three_and_the_culprit(self) -> None:
        faults = [
            fault("a", "memory_growth", ("db",)),
            fault("b", "cpu_saturation", ("web",)),
            fault("c", "disk_fill", ("db",)),
            fault("d", "io_saturation"),
        ]
        judgements = [
            Judgement(faults[0], Diagnosis(("memory_growth",), "db", False)),
            Judgement(faults[1], Diagnosis(("memory_growth", "x", "cpu_saturation"), "db", False)),
            Judgement(faults[2], Diagnosis(("memory_growth",), "db", False)),
            Judgement(faults[3], Diagnosis(("io_saturation",), None, False)),
        ]
        score = score_judgements(judgements)
        self.assertEqual((score.cases, score.top1, score.top3), (4, 0.5, 0.75))
        self.assertAlmostEqual(score.culprit_hit or 0.0, 2 / 3)

    def test_undetermined_and_unparsed_replies_are_misses_and_reported(self) -> None:
        faults = [fault("a", "m"), fault("b", "m"), fault("c", "m"), fault("d", "m")]
        judgements = [
            Judgement(faults[0], Diagnosis(("m",), None, False)),
            Judgement(faults[1], Diagnosis(("m",), None, True)),
            Judgement(faults[2], None),
            Judgement(faults[3], Diagnosis(("other",), None, False)),
        ]
        score = score_judgements(judgements)
        self.assertEqual(score.top1, 0.25)
        self.assertEqual((score.undetermined, score.unparsed), (1, 1))
        self.assertEqual((score.undetermined_rate, score.unparsed_rate), (0.25, 0.25))
        self.assertIsNone(score.culprit_hit)

    def test_no_faults_is_unavailable_and_not_zero(self) -> None:
        score = score_judgements([])
        self.assertIsNone(score.top1)
        self.assertEqual(score.reason, "there are no faults to diagnose")


class HookTests(unittest.TestCase):
    def test_every_fault_gets_a_prompt_with_its_own_window(self) -> None:
        trace = build({gauge(): [float(index) for index in range(400)]})
        timeline = Timeline((fault("a", "memory_growth", ("db",), 100), fault("b", "cpu", (), 250)))
        model = Scripted(reply(["memory_growth"], "db"), "no idea")
        judgements = diagnose_run(model, trace, timeline, ["memory_growth", "cpu"], DumpConfig())
        self.assertEqual(len(model.prompts), 2)
        self.assertNotEqual(model.prompts[0], model.prompts[1])
        self.assertTrue(
            all("Mechanism classes: cpu, memory_growth" in item for item in model.prompts)
        )
        self.assertEqual(judgements[0].diagnosis, Diagnosis(("memory_growth",), "db", False))
        self.assertIsNone(judgements[1].diagnosis)
        self.assertEqual(score_judgements(judgements).top1, 0.5)

    def test_b6_is_an_interface_that_was_not_run(self) -> None:
        info = next(item for item in CATALOG if item.id == "b6")
        self.assertEqual(info.status, INTERFACE_ONLY)
        self.assertIn(NOT_RUN, info.detail)
