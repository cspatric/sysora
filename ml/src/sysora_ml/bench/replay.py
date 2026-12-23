import subprocess
import tempfile
from pathlib import Path

from ..evaluation.alerts import Alert, AlertError, parse_alerts
from .errors import BenchError

DEFAULT_TIMEOUT = 300.0
TAIL = 400


class ReplayError(BenchError):
    pass


def replay_alerts(
    binary: Path, config: Path, trace: Path, timeout: float = DEFAULT_TIMEOUT
) -> tuple[Alert, ...]:
    argv = [str(binary), "--config", str(config), "replay", "--format", "json", str(trace)]
    with tempfile.TemporaryDirectory(prefix="sysora-replay-") as scratch:
        try:
            done = subprocess.run(
                argv,
                capture_output=True,
                text=True,
                timeout=timeout,
                check=False,
                cwd=scratch,
                stdin=subprocess.DEVNULL,
            )
        except subprocess.TimeoutExpired as error:
            raise ReplayError(f"the replay did not finish within {timeout:g} s") from error
        except OSError as error:
            raise ReplayError(f"the agent binary could not be started: {error}") from error
    if done.returncode != 0:
        tail = done.stderr.strip()[-TAIL:]
        raise ReplayError(f"the replay exited with status {done.returncode}: {tail}")
    try:
        return tuple(sorted(parse_alerts(done.stdout.splitlines()), key=lambda alert: alert.at))
    except AlertError as error:
        raise ReplayError(f"the replay printed something that is not a finding: {error}") from error
