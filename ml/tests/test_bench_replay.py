import json
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from fakeagent import finding, write_agent
from sysora_ml.bench.replay import DEFAULT_TIMEOUT, ReplayError, replay_alerts
from tracekit import START


class ReplayTests(unittest.TestCase):
    def setUp(self) -> None:
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)
        self.config = self.root / "sysora.toml"
        self.config.write_text("[agent]\n", encoding="utf-8")
        self.trace = self.root / "trace.jsonl"
        self.trace.write_text("", encoding="utf-8")

    def test_the_agent_gets_an_argument_list_and_no_shell(self) -> None:
        done = subprocess.CompletedProcess([], 0, stdout="", stderr="")
        with mock.patch("sysora_ml.bench.replay.subprocess.run", return_value=done) as run:
            replay_alerts(Path("/opt/agent/sysora"), self.config, self.trace, 7.0)
        arguments, options = run.call_args
        self.assertEqual(
            arguments[0],
            [
                "/opt/agent/sysora",
                "--config",
                str(self.config),
                "replay",
                "--format",
                "json",
                str(self.trace),
            ],
        )
        self.assertFalse(options.get("shell", False))
        self.assertEqual(options["timeout"], 7.0)
        self.assertIs(options["stdin"], subprocess.DEVNULL)

    def test_the_replay_runs_in_a_scratch_directory_that_is_not_the_run(self) -> None:
        done = subprocess.CompletedProcess([], 0, stdout="", stderr="")
        with mock.patch("sysora_ml.bench.replay.subprocess.run", return_value=done) as run:
            replay_alerts(Path("agent"), self.config, self.trace)
        options = run.call_args.kwargs
        self.assertNotEqual(Path(options["cwd"]), self.root)
        self.assertFalse(Path(options["cwd"]).exists())
        self.assertEqual(options["timeout"], DEFAULT_TIMEOUT)

    def test_a_real_process_is_called_in_the_documented_order(self) -> None:
        log = self.root / "arguments.jsonl"
        agent = write_agent(self.root / "agent", lines=[finding(START + 1_000)], log=log)
        replay_alerts(agent, self.config, self.trace)
        called = json.loads(log.read_text(encoding="utf-8").splitlines()[0])
        self.assertEqual(
            called, ["--config", str(self.config), "replay", "--format", "json", str(self.trace)]
        )

    def test_findings_are_parsed_and_sorted_by_time(self) -> None:
        agent = write_agent(
            self.root / "agent",
            lines=[finding(START + 5_000), finding(START + 1_000, "cpu"), finding(START + 3_000)],
        )
        alerts = replay_alerts(agent, self.config, self.trace)
        self.assertEqual(
            [alert.at for alert in alerts], [START + 1_000, START + 3_000, START + 5_000]
        )
        self.assertEqual(alerts[0].domain, "cpu")

    def test_only_raised_findings_are_alerts(self) -> None:
        cleared = json.dumps({**json.loads(finding(START + 2_000)), "phase": "cleared"})
        agent = write_agent(self.root / "agent", lines=[finding(START + 1_000), cleared])
        self.assertEqual(len(replay_alerts(agent, self.config, self.trace)), 1)

    def test_no_output_is_no_alert(self) -> None:
        agent = write_agent(self.root / "agent")
        self.assertEqual(replay_alerts(agent, self.config, self.trace), ())

    def test_a_failing_agent_is_an_error_with_its_status_and_message(self) -> None:
        agent = write_agent(self.root / "agent", status=3, stderr="the trace is torn")
        with self.assertRaises(ReplayError) as caught:
            replay_alerts(agent, self.config, self.trace)
        self.assertIn("status 3", str(caught.exception))
        self.assertIn("the trace is torn", str(caught.exception))

    def test_a_long_message_is_cut_to_its_tail(self) -> None:
        agent = write_agent(self.root / "agent", status=1, stderr="x" * 5_000 + "the end")
        with self.assertRaises(ReplayError) as caught:
            replay_alerts(agent, self.config, self.trace)
        self.assertLess(len(str(caught.exception)), 600)
        self.assertIn("the end", str(caught.exception))

    def test_output_that_is_not_a_finding_is_an_error(self) -> None:
        agent = write_agent(self.root / "agent", lines=["not json at all"])
        with self.assertRaises(ReplayError) as caught:
            replay_alerts(agent, self.config, self.trace)
        self.assertIn("not a finding", str(caught.exception))

    def test_a_missing_binary_is_an_error(self) -> None:
        with self.assertRaises(ReplayError) as caught:
            replay_alerts(self.root / "absent", self.config, self.trace)
        self.assertIn("could not be started", str(caught.exception))

    def test_a_replay_that_takes_too_long_is_an_error(self) -> None:
        error = subprocess.TimeoutExpired(["agent"], 2.0)
        with (
            mock.patch("sysora_ml.bench.replay.subprocess.run", side_effect=error),
            self.assertRaises(ReplayError) as caught,
        ):
            replay_alerts(Path("agent"), self.config, self.trace, 2.0)
        self.assertIn("within 2 s", str(caught.exception))

    def test_a_real_process_that_does_not_finish_is_stopped(self) -> None:
        agent = write_agent(self.root / "agent", sleep=60.0)
        with self.assertRaises(ReplayError) as caught:
            replay_alerts(agent, self.config, self.trace, 0.5)
        self.assertIn("did not finish", str(caught.exception))


if __name__ == "__main__":
    unittest.main()
