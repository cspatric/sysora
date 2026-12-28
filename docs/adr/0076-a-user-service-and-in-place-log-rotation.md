# 0076. A user service and in-place log rotation for an agent without root

- **Status:** Accepted. The unit and the rotation ran on one host, see [Consequences](#consequences).
- **Date:** 2026-12-22
- **Deciders:** Sysora maintainers

## Context

A review of the first releases pointed at three things about running the agent as a regular user. `sysora agent start` is meant for a try, because nothing starts that agent again after a crash, a logout or a reboot. Nothing rotated its log while it ran, so a long run could fill the state directory. And the way to run the agent continuously was the unit in `deploy/systemd`, which a person needs root to install.

Many of the hosts where someone first tries Sysora give no root access. The agent opens no port and only reads the host, so a failure of the supervisor or of the unit is not a security event, but a host that runs the agent for weeks still needs a restart after a failure and a ceiling on what the agent may use.

The unit in `deploy/systemd` cannot be installed by a user as it is. It uses `DynamicUser`, `StateDirectory` and a set of sandboxing options that a user manager may not be able to set up, and a unit that fails to start on the host of the person who installs it is worse than a lighter one.

## Decision

We will add `sysora service install`, `uninstall` and `status`, which manage one systemd user unit, and we will rotate the log of an agent that `sysora agent start` launched while that agent runs.

- **A user unit, written by the command.** `install` writes `sysora.service` in the user unit directory, runs `systemctl --user daemon-reload`, `enable` and `restart`, and reads the lingering state from `loginctl`. The command never calls `sudo`, and it refuses to run as root, where the unit for the whole host applies.
- **What the unit keeps.** `Restart=on-failure`, `NoNewPrivileges`, `LockPersonality`, `RestrictRealtime`, `RestrictSUIDSGID`, and the cgroup limits of the system unit, `MemoryMax=256M` and `TasksMax=64`. It leaves out the options that change the mount namespace, the network or the system calls. None was tried on a user manager, and the agent only reads.
- **What it refuses.** The built-in defaults, because a service needs a file to read again after a restart. A unit that another tool wrote, unless `--force` is given, which keeps a backup. A second agent: unless `--no-start` is given, the install stops when the status file names a running agent that is not the service, because two agents would write the same status file and the same record files. A path with a control character, which cannot go into a unit file.
- **Lingering changes only on request.** Without lingering, a user service stops at the last logout and does not start at boot. `install` and `status` say how it stands, and `--enable-linger` is the only thing that runs `loginctl enable-linger`, because that changes a setting of the host that stays after the command.
- **The paths are absolute.** `ExecStart` names the binary that ran the command and the configuration file, quoted for the unit syntax, so the unit does not depend on the working directory or on `PATH`.
- **Rotation inside the agent.** `agent start` sets `SYSORA_AGENT_LOG` to the path of the log. When `sysora run` finds that variable, it starts a thread, `sysora-log-rotation`, that looks at the size of the file once a minute. A file over 16 MiB is copied to `agent.log.1` after the numbered copies are shifted, three are kept, and the file is truncated in place. The agent holds the file open for appending, so it writes at the start of the same file.
- **A warning for the socket.** `sysora doctor` adds a `container names` line when the setting is on, and warns when the Docker socket belongs to root, because whoever can open it controls the host.

## Alternatives considered

- **`agent start` supervises the agent itself.** A resident supervisor process doubles what the agent costs on a small host, and it is a second thing to restart. A service manager already does it and is on the host.
- **A cron `@reboot` entry.** It does not restart after a failure, it limits nothing, and the command would edit the crontab of the user without being asked.
- **Run the unit for the whole host through `sudo` from the command.** The command line would call `sudo`, which Sysora does not do. The unit for the whole host stays a documented, manual step.
- **Copy all of the hardening of the system unit.** Some of those options need privileges or a user namespace that a user manager does not always have, and the effect on a host was not tested. A lighter unit that starts is better than a stricter one that may not.
- **Enable lingering during `install`.** It is a persistent setting of the host that the person did not ask for. The command says how to change it, and does it with one flag.
- **Rotate by renaming the file and reopening it on a signal.** It loses no line, but the agent's output is a file descriptor that `agent start` opened and passed on, and the agent cannot reopen it without a new mechanism. SIGHUP is already the reload signal.
- **`logrotate`.** A configuration for the log in a user's state directory needs root or a user-level setup, and the rotation would not travel with the agent.
- **A helper process that reads a pipe and writes the rotating file.** It adds a process for the sake of a log.
- **Rotate the output of every agent, whoever started it.** An agent that a service manager supervises writes to the journal, which has its own limits, and an agent under `sysora run` by hand writes where the operator chose. The variable limits the rotation to the one case where `agent start` chose the file.

## Consequences

- **Positive:** a person without root can keep the agent running across failures, with a memory and task ceiling, and the log of a long `agent start` run stays bounded. The refusals stop the three likely mistakes: root, a second agent and another tool's unit.
- **Negative:** the user unit has less hardening than the unit for the whole host, and the agent runs with everything that its user can do. `MemoryMax` takes effect only when the user manager has the memory controller. Copying and then truncating can leave a few lines in neither file, and the log can pass 16 MiB for up to a minute. An agent that `agent start` did not start is not rotated. The unit names the binary by path, so a moved binary needs `service install` again.
- **Follow-ups:** **Verify** what no run covered: a reboot with lingering on, `--enable-linger`, `--force` against a real manager, another systemd version, a user manager without the memory controller, a build installed through npm, and an agent that runs until its log reaches 16 MiB. What did run, on one Ubuntu 24.04 host with systemd 255, is listed in [the command reference](../cli.md#service).
