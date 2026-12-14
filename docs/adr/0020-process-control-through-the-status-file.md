# 0020. Process control through the status file

- **Status:** Proposed
- **Date:** 2026-12-14
- **Deciders:** Project owner

## Context

`sysora run` keeps the terminal until it gets SIGINT or SIGTERM. A person who wants the agent in the background, without root and without a service manager, has the shell recipe of [Deployment](../deployment.md#without-root-access): start it with `setsid -f nohup ... run`, and stop it with `pkill -u "$USER" -x sysora`. The pattern in `pkill` matches every process of that user that is called `sysora`, so it also stops a second agent with another configuration, and it says nothing when no agent runs. Nothing in the binary could answer "is an agent running, and which process is it".

The status file is where the agent says that it runs ([ADR 0008](0008-cloud-native-agent-contract.md), point 2). It held the state and the time of the last round, and it did not name the process. Five more facts bear on the design:

- A process id is not an identity. The kernel reuses the numbers, and an agent that crashed or was killed leaves a status file that still says `running`, with a number that another program may hold by now.
- The agent can run where the command cannot see it: in a container, which is another pid namespace.
- The workspace forbids `unsafe` code in its own crates (`unsafe_code = "forbid"`). The standard library has no safe `fork`. It can start a child in its own process group, and `rustix` wraps `kill` safely.
- Under systemd the unit sets `DynamicUser=yes` and `Restart=on-failure`, and the service manager owns the life of the process ([Deployment](../deployment.md#bare-metal-or-vm-with-systemd)).
- [CONTRIBUTING.md](../../CONTRIBUTING.md) asks for an ADR before a change that writes outside the status file, the sinks and the logs. The new commands write a log file and, for a moment, a probe file next to the status file, and `sysora stop` is the first command that acts on another process.

## Decision

We will control the agent through its status file and nothing else. The agent records its process id in the status file, and `sysora agent start` and `sysora stop` find the agent through it.

1. **The status file names the process.** `StatusReport` gets an optional `pid`, the process id of the agent that writes the report. Every report has it, the final one that says `running: false` included. A file written by an earlier version has no `pid` and still loads.
2. **A pid is trusted only after the process is checked.** `/proc/<pid>/stat` must exist and the process must not be a zombie. `/proc/<pid>/comm` must say `sysora`. The start time of the process, worked out from its `stat` and the boot time in `/proc/stat`, must be within 60 seconds of `started_at` in the status file.
3. **The commands refuse to guess.** When the status file says `running` and has no `pid`, whatever its age, the command exits 1, says why and signals nothing. It does the same when the file is fresh, no older than three intervals, and the process cannot be matched. When the file is not fresh and the process is gone or is another program, the agent is not running. A process that passes the checks is the agent, whatever the age of the file, so a hung agent can be stopped.
4. **`stop` sends SIGTERM and waits.** The signal goes to that one process, never to a group, and never SIGKILL. `stop` then waits until the process is gone, for `--timeout` (10 seconds by default), and exits 1 if the agent is still there. A process is gone when its entry in `/proc` has vanished or is a zombie, or when its number belongs to a process that started later. `stop` is a short name for `agent stop`.
5. **`start` runs the same binary again.** Before it opens the log or starts anything, it checks that the status file can be written: it creates the directory of `status.path` as the agent does, writes a probe file `.sysora-probe-<pid>` in it and removes it. Then it runs `sysora [--config <file>] run` from the path of the running executable, with standard input from `/dev/null`, standard output and error appended to `agent.log` in the state directory, and in its own process group. It waits up to 10 seconds for the status file to say `running` with the pid of the child. A child that exits first makes `start` fail and show the end of the log. It refuses when an agent runs, when it cannot tell whether one runs, when `[status] enabled` is `false`, and when the status file cannot be written.
6. **Nothing else keeps the state.** There is no pid file, no daemonizing crate, no double fork, no control socket and no `unsafe` code.

## Alternatives considered

- **A pid file.** Not chosen. It is a second file to write, to keep in step with the status file and to remove, and it has the same identity problem: a pid file left by a crash needs the same `/proc` checks. The status file already exists, the agent writes it atomically on every round, and `status` and `health` read it. A pid file also needs another writable path in a container with a read-only root.
- **A double fork, or a crate that daemonizes.** Not chosen. The standard library has no safe `fork`, so the code would live in a dependency, and a daemon changes the working directory, the mask and the open descriptors of the process for no gain. A command that starts a child in its own process group does what is needed, and it can wait for the first status, return the pid and show the log when the child fails. A daemon that detaches itself can do none of that.
- **systemd only.** Not enough. The unit stays the recommended way to run a host service. It needs root, a unit file and systemd, and a person who installed the package from npm, a developer, or a host without root has none of them. The commands do not replace the unit, and under a service manager they are not the way to stop the agent.
- **A control socket.** Not chosen. It is a listening endpoint that needs a writable path and an access policy, and the agent opens no port by design ([ADR 0008](0008-cloud-native-agent-contract.md), points 2 and 5). SIGTERM is already how `run` stops, so a signal needs no new code in the agent. A socket would add a way to ask for more than a stop, which nothing needs yet.

## Consequences

- **Positive:**
  - A person without root has `sysora agent start`, `sysora status` and `sysora stop`, and no shell recipe.
  - `stop` cannot reach the wrong process. `pkill -x sysora` stops every process of that name, and `stop` signals the one process that the status file names, after the checks of point 2.
  - The agent changes by one field. The rest is in the CLI.
  - The commands need no daemon code, no `unsafe` and no new dependency. `rustix`, which the CLI already used, wraps `kill`.
- **Negative:**
  - They work only while `[status] enabled` is `true`. With the status file off they refuse, and the message points to the service manager or to `kill`. A person who turns the file off, as the interactive setup allows, loses the commands.
  - An agent that cannot write its status file would run where `status` and `stop` cannot see it, and a second `start` would start another one. So `start` refuses when it cannot write the status file. It exits 1, prints nothing on stdout, creates no log and starts nothing. The built-in default path, `/run/sysora/status.json`, is such a path for a regular user, so a regular user with no configuration file gets the refusal, and runs `sysora init` or sets `path` in `[status]`.
  - A start that the agent does not confirm within 10 seconds exits 0 and says so. With a directory that can be written, the agent writes its first status before its first round, so this is a slow start and not a wrong setting. The agent keeps running. Until it reports, `stop` says that there is no agent to stop, and a second `start` starts a second agent.
  - `stop` reads `status.path` from its own configuration, so a wrong `--config` looks at the wrong file.
  - There is no force kill. An agent that does not exit within the timeout stays up, and the person ends it with `kill`.
  - The check needs `/proc` and a process called `sysora`. A binary under another name is never taken for the agent, so `stop` refuses it.
  - Closing the terminal did not stop the agent in one check by hand, and that is not a guarantee. The log is not rotated while the agent runs, and the records of a `stdout` sink, which is the default, go into it.
- **Risks:**
  - A process called `sysora` that started within 60 seconds of the agent and got its number could pass the check. It needs the agent to die soon after it started and the number to come round again, which is unlikely, and no test covers it.
  - An agent that runs in another pid namespace and stops updating its file is reported as not running, because its pid cannot be found. Under a fresh status the commands refuse instead.
  - The status file is trusted for the pid. A person who can write the file can name any process called `sysora`, with a matching start time, and `stop` will send it SIGTERM if the caller may signal it. The checks limit the harm to that, and the file stays in the path that the configuration names. No test covers a forged file beyond a foreign process and a start time out of range.
- **How it was verified:**
  - Unit tests cover the reading of `/proc/<pid>/stat` for names with spaces and parentheses and for short or damaged lines. They cover the identity checks: the name, the start time inside and outside the 60 second tolerance, a zombie, a missing process, and a boot time or clock that cannot be read. They cover each outcome of the lookup: no file, stopped, running, a hung agent that is still found, dead, unverified in another namespace, unverified because it is another program, and a status without a pid. They also cover the log: the private mode, appending, moving it aside above 16 MiB, and showing only what this start wrote. They cover the status check of `start`: a directory that is missing is created and left without a trace, and a dangling symlink in place of the status directory stops the start before the log exists. The symlink fails for root too, so the test does not depend on the user who runs it.
  - Integration tests start the real binary in the background and check the status file and the pid, refuse a second start, stop it, start it again, and refuse to signal a process that is not the agent, using a status file that names the test process. They also show the end of the log after an early exit, stop with no status file, and refuse both commands with the status file off. With a dangling symlink in place of the status directory, `agent start` exits 1, prints nothing on stdout, names `sysora init` in its message and creates no log.
  - By hand, on one host with a debug build: `stop --timeout 2s` on a suspended agent exited 1 and left it running, and it exited cleanly after it was resumed. A status file that names `sleep` was refused by `stop` and by `agent start`, and a stale one naming a missing process gave `not running`. A status path in a directory that the user cannot write was refused by `agent start`: exit 1, nothing on stdout, no process started and the log left as it was. With no configuration file, as a regular user in an empty home directory, `agent start` was refused for the built-in status path: exit 1, nothing on stdout and nothing created. Closing the terminal that ran `agent start` did not stop the agent, and `sysora stop` stopped it afterwards.
  - **Not verified, Verify:** a stop of a systemd service, as root and as a regular user, and a start from a service manager. A logout where systemd-logind has `KillUserProcesses=yes`. A signal refused because the process belongs to another user, which has a message and no test. An agent in a real container. The npm launcher. Any system other than Linux. The 10-second case of an unconfirmed start: no test and no run of the current build reached it.
- **Follow-ups:**
  - Decide whether a start that the agent does not confirm within 10 seconds should exit 1. It exits 0 today. The cause that was seen before, a status path that cannot be written, is now refused up front, so what is left is a slow start.
  - The project owner decides whether this ADR is accepted. Until then the commands can be removed, and the `pid` field can stay, because it is optional and nothing else reads it.
