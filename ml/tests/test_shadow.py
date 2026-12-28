import json
import unittest

from sysora_ml.evaluation import AlertError, read_alerts
from test_evaluate import INTERVAL_MS, START, RunFilesCase, finding, run_cli


def shadow(at: int) -> str:
    record = json.loads(finding(at))
    record["record"] = "shadow"
    record["observer"] = "model-shadow"
    record["rule"] = "gru-memory"
    return json.dumps(record)


class ShadowAlertTests(RunFilesCase):
    def setUp(self) -> None:
        super().setUp()
        lines = [finding(START + 100 * INTERVAL_MS), shadow(START + 205 * INTERVAL_MS)]
        self.alerts.write_text("\n".join(lines) + "\n", encoding="utf-8")

    def test_shadow_records_are_ignored_unless_asked_for(self) -> None:
        plain = read_alerts(self.alerts)
        self.assertEqual([alert.observer for alert in plain], ["threshold"])
        promoted = read_alerts(self.alerts, include_shadow=True)
        self.assertEqual([alert.observer for alert in promoted], ["threshold", "model-shadow"])

    def test_a_malformed_shadow_record_is_still_an_error(self) -> None:
        record = json.loads(shadow(START))
        del record["metric"]
        self.alerts.write_text(json.dumps(record) + "\n", encoding="utf-8")
        with self.assertRaises(AlertError):
            read_alerts(self.alerts, include_shadow=True)

    def test_compare_shadow_judges_the_promoted_model(self) -> None:
        files = [str(self.trace), str(self.timeline), str(self.alerts)]
        code, out, _ = run_cli(["compare", "--run", *files, "--shadow", "--format", "json"])
        self.assertEqual(code, 0)
        document = json.loads(out)
        self.assertEqual(document["second"]["detector"], "alerts with shadow models promoted")
        as_running = document["first"]["recall"]
        promoted = document["second"]["recall"]
        self.assertNotEqual(as_running, promoted)

    def test_shadow_does_not_combine_with_a_baseline_or_second_alerts(self) -> None:
        files = [str(self.trace), str(self.timeline), str(self.alerts)]
        for extra in (["--baseline", "b1"], []):
            run = files if extra else [*files, str(self.alerts)]
            code, _, err = run_cli(["compare", "--run", *run, "--shadow", *extra])
            self.assertEqual(code, 2)
            self.assertTrue(err.startswith("error:"))


if __name__ == "__main__":
    unittest.main()
