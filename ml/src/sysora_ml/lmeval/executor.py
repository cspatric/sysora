import os
import selectors
import signal
import subprocess
import time
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import Protocol

DEFAULT_PATH = "/usr/local/bin:/usr/bin:/bin"
DEFAULT_MAX_OUTPUT_BYTES = 65_536
READ_CHUNK = 65_536
POLL_SECONDS = 0.05
DRAIN_SECONDS = 0.2
REAP_SECONDS = 5.0
MAXIMUM_ARGV_ITEMS = 256
MAXIMUM_ARGV_ITEM_LENGTH = 4_096
SHELLS = frozenset({"ash", "bash", "csh", "dash", "fish", "ksh", "sh", "tcsh", "zsh"})


class ExecutorError(ValueError):
    pass


@dataclass(frozen=True)
class ExecutionResult:
    exit_code: int | None
    timed_out: bool
    output: str
    output_truncated: bool
    seconds: float
    launch_error: str | None = None

    @property
    def started(self) -> bool:
        return self.launch_error is None

    @property
    def passed(self) -> bool:
        return self.started and not self.timed_out and self.exit_code == 0


class Executor(Protocol):
    def run(self, argv: Sequence[str], *, cwd: Path, timeout_seconds: float) -> ExecutionResult: ...


def check_argv(argv: Sequence[str]) -> list[str]:
    if isinstance(argv, str):
        raise ExecutorError("a command is a list of arguments, never a shell string")
    items = list(argv)
    if not items:
        raise ExecutorError("a command needs at least a program")
    if len(items) > MAXIMUM_ARGV_ITEMS:
        raise ExecutorError(f"a command has at most {MAXIMUM_ARGV_ITEMS} arguments")
    for item in items:
        if not isinstance(item, str) or not item:
            raise ExecutorError("every argument of a command is a non-empty string")
        if "\0" in item:
            raise ExecutorError("an argument of a command cannot hold a NUL character")
        if len(item) > MAXIMUM_ARGV_ITEM_LENGTH:
            raise ExecutorError(
                f"an argument of a command is at most {MAXIMUM_ARGV_ITEM_LENGTH} characters"
            )
    if Path(items[0]).name in SHELLS:
        raise ExecutorError("a shell is not a valid program: pass the program and its arguments")
    return items


class LocalExecutor:
    def __init__(
        self,
        *,
        max_output_bytes: int = DEFAULT_MAX_OUTPUT_BYTES,
        path: str = DEFAULT_PATH,
        extra_environment: Mapping[str, str] | None = None,
    ) -> None:
        if max_output_bytes < 1:
            raise ExecutorError("the output cap must be at least one byte")
        self._max_output_bytes = max_output_bytes
        self._path = path
        self._extra = dict(extra_environment or {})

    def _environment(self, cwd: Path) -> dict[str, str]:
        return {
            "PATH": self._path,
            "HOME": str(cwd),
            "TMPDIR": str(cwd),
            "LANG": "C.UTF-8",
            "LC_ALL": "C.UTF-8",
            "PYTHONDONTWRITEBYTECODE": "1",
            "PYTHONHASHSEED": "0",
            "PYTHONNOUSERSITE": "1",
            "GIT_CONFIG_GLOBAL": os.devnull,
            "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_CEILING_DIRECTORIES": str(cwd.parent),
            **self._extra,
        }

    def run(self, argv: Sequence[str], *, cwd: Path, timeout_seconds: float) -> ExecutionResult:
        items = check_argv(argv)
        if timeout_seconds <= 0:
            raise ExecutorError("the timeout must be above zero seconds")
        began = time.monotonic()
        try:
            process = subprocess.Popen(
                items,
                cwd=cwd,
                env=self._environment(cwd),
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                shell=False,
                close_fds=True,
                start_new_session=True,
            )
        except OSError as error:
            reason = f"{type(error).__name__}: {error.strerror or error}"
            return ExecutionResult(None, False, "", False, time.monotonic() - began, reason)
        deadline = began + timeout_seconds
        output, truncated, timed_out = self._collect(process, deadline)
        if not (timed_out or truncated):
            timed_out = not self._finished(process, deadline)
        exit_code = None if timed_out or truncated else process.returncode
        self._kill_group(process)
        self._reap(process)
        return ExecutionResult(
            exit_code=exit_code,
            timed_out=timed_out,
            output=output.decode("utf-8", errors="replace"),
            output_truncated=truncated,
            seconds=time.monotonic() - began,
        )

    @staticmethod
    def _finished(process: subprocess.Popen[bytes], deadline: float) -> bool:
        try:
            process.wait(timeout=max(deadline - time.monotonic(), 0.0))
        except subprocess.TimeoutExpired:
            return False
        return True

    @staticmethod
    def _kill_group(process: subprocess.Popen[bytes]) -> None:
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            return

    @staticmethod
    def _reap(process: subprocess.Popen[bytes]) -> None:
        try:
            process.wait(timeout=REAP_SECONDS)
        except subprocess.TimeoutExpired:
            return
        finally:
            if process.stdout is not None:
                process.stdout.close()

    def _collect(
        self, process: subprocess.Popen[bytes], deadline: float
    ) -> tuple[bytes, bool, bool]:
        stream = process.stdout
        if stream is None:
            return b"", False, False
        buffer = bytearray()
        descriptor = stream.fileno()
        os.set_blocking(descriptor, False)
        grace: float | None = None
        with selectors.DefaultSelector() as selector:
            selector.register(descriptor, selectors.EVENT_READ)
            while True:
                now = time.monotonic()
                if now >= deadline:
                    return bytes(buffer), False, True
                if grace is not None and now >= grace:
                    return bytes(buffer), False, False
                if not selector.select(timeout=min(POLL_SECONDS, deadline - now)):
                    if grace is None and process.poll() is not None:
                        grace = time.monotonic() + DRAIN_SECONDS
                    continue
                try:
                    chunk = os.read(descriptor, READ_CHUNK)
                except BlockingIOError:
                    continue
                if not chunk:
                    return bytes(buffer), False, False
                room = self._max_output_bytes - len(buffer)
                buffer += chunk[:room]
                if len(chunk) > room:
                    return bytes(buffer), True, False
