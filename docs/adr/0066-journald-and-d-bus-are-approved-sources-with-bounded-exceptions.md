# 0066. journald and D-Bus are approved sources, each with bounded exceptions

- **Status:** Accepted
- **Date:** 2026-12-22
- **Deciders:** Project maintainers

## Context

[ADR 0026](0026-context-sources-beyond-the-kernel.md) left two sources open: the systemd D-Bus API and journald. It gave two reasons for not building them. A D-Bus client needs the wire protocol and its authentication, and no system bus was available to the tests. A journald reader that runs `journalctl` breaks the rule that the agent starts no process outside a fixed, reviewed set, so it needed its own approval, argument checks, a time limit and an output cap.

The maintainers have now approved both sources. What changed in the facts:

- A fake bus server can be written in the tests, with hostile replies, and the system bus of the development host is reachable without privilege: a user without root listed 1,008 units and read their properties ([ADR 0067](0067-a-small-read-only-d-bus-client-in-the-repository.md)).
- `journalctl` on the development host (systemd 255) is readable by the user, and a test can stand in a fake `journalctl` script that prints crafted output, hangs, floods or fails, so the process boundary can be tested without systemd.

The rules that still apply: the agent runs no shell and no model-generated argument vector ([ADR 0010](0010-principles-for-autonomous-operation.md)), has no `unsafe` code, and keeps text from logs out of records unless the operator asks ([ADR 0015](0015-model-providers-data-classes-and-egress.md)).

## Decision

We supersede the D-Bus and journald points of ADR 0026. The HTTP and Git points of that ADR stand.

- **D-Bus is approved, read-only.** The client is the `sysora-dbus` crate, behind the `dbus` cargo feature of `sysora-collectors`, and the collector is `systemd-units`. It connects to a Unix socket, sends the calls on a fixed list of read-only methods, and refuses anything else before it writes. The list, the bounds and the reasons for writing the client in the repository are in ADR 0067. The agent never calls a method that changes the state of a unit.
- **journald is approved through a fixed `journalctl` call.** The collector is `journal`, behind the `journal` cargo feature and an explicit entry in `collectors.optional`. This is an **exception to the rule that the agent starts no process**, and it is allowed only with all of these bounds, each of them tested with a fake `journalctl`:
  - The executable is the first usable path of a configured list of absolute paths (default `/usr/bin/journalctl` and `/bin/journalctl`). It is never looked up in `PATH`, and a path that is not a regular executable file is skipped.
  - The argument vector is built by the code from validated settings: the cursor it kept, the entry limit, the output fields and the directory setting. No text of a log, of a model or of a configuration string is split into arguments, and no argument starts from data read from the journal except a cursor that the previous run returned, which is checked against a strict character set and length before it is reused.
  - The environment is cleared and only `LC_ALL=C` is set. Standard input is `/dev/null`. There is no shell. The process runs as the agent's own user and gains nothing.
  - The run has a wall-clock timeout, an output cap in bytes, a cap on one line, and a limit on entries per round. When any of them is reached the process is killed and reaped, and what was read before is still counted. A guard kills and reaps the child on every path out of the function, including an error.
  - Standard error is read up to 4 KiB, only to tell the failure kinds apart, and is never stored or logged as text.
  - The output is `-o json`, one object per line, parsed by a strict parser with the bounds above. A line that does not parse is counted and skipped.
  - Message text is never read unless the operator sets `capture_messages`. When they do, the text is bounded, passes through `sysora-redact`, and is capped in count and bytes per round.
  - The position is a journal cursor kept in memory, so an entry is not counted twice, and it is reset when the boot identifier changes or `journalctl` refuses the cursor.
- **Both stay opt-in and bounded.** A collector that is listed and cannot work says why: `unsupported` when there is no bus or no `journalctl`, `denied` when the agent may not read, `degraded` with a reason when it works in part. A value that cannot be read is never a zero.

## Alternatives considered

- **Reading the journal files directly.** The format is binary, compressed and changes between systemd versions, and a parser of untrusted binary files is a larger risk than a bounded call of the tool that owns the format.
- **`libsystemd` through FFI (`sd_journal`).** Needs a C library and `unsafe` code, which the workspace forbids.
- **`systemd-journal-gatewayd`.** A network service that the agent would have to reach, and that the operator would have to run.
- **`systemctl` or `busctl` as a process for unit states.** More process execution for what a read-only socket client does without one.
- **Staying with the cgroup tree only.** It cannot see failed or stopped units, restart counters or exit results, which is the evidence that explains most service incidents.

## Consequences

- **Positive:** failed units, restart counts, flapping services and the priority and unit mix of the journal become visible, with no new dependency for the D-Bus part, and the process exception is narrow enough to test and to audit in one module.
- **Negative:** the agent can now execute a program, even with these bounds, so the `journal` feature is off in a default build and the collector is off unless listed. Reading the journal needs a group (`systemd-journal` or `adm`) or root, and the unit and container that Sysora ships do not grant it, so it is `denied` or `limited` there until the operator changes that.
- **Follow-ups:** run both collectors on a host with the shipped unit and in a container, which was not possible here (**Verify**); run `journal` on a host with `dbus-broker` and on one with a volatile journal; decide whether the release workflow enables the features.
