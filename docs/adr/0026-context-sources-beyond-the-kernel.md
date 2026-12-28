# 0026. Context sources beyond the kernel

- **Status:** Accepted. The D-Bus and journald points are superseded by [ADR 0066](0066-journald-and-d-bus-are-approved-sources-with-bounded-exceptions.md); the others stand.
- **Date:** 2026-12-18
- **Deciders:** Project maintainers

## Context

Kernel counters say that something is wrong and rarely why. Three kinds of context help to say why without knowing the application: whether the services that systemd manages are running, whether a configured endpoint still answers, and whether the code or the deployment changed recently. The sources are journald, the systemd D-Bus API, HTTP health checks and Git metadata. Each one reaches beyond `/proc` and `/sys`, so each needs a decision about privilege, execution, network and data classes.

Rules that apply: the agent runs no shell and no model-generated argument vector ([ADR 0010](0010-principles-for-autonomous-operation.md)), makes no network call by default ([ADR 0008](0008-cloud-native-agent-contract.md)), has no `unsafe` code, and collects commit messages and author names only when configured ([ADR 0015](0015-model-providers-data-classes-and-egress.md)).

## Decision

- **Unit state:** derived from cgroup paths, without D-Bus (`units`). It sees running units and frozen cgroups, not failed or stopped units.
- **D-Bus:** not built. A client needs the D-Bus wire protocol and its authentication, which means either a large dependency or a protocol implementation that this project cannot test here, because no system bus is available to the tests. It also reaches a privileged daemon. Failed units and restart counts stay **not built**.
- **journald:** not built. The two candidates are the journal file format, which is a binary format with compression and changes between systemd versions, and a fixed `journalctl` call with bounded output. Running a process breaks the rule that the agent starts no process outside a fixed, reviewed set, so it would need its own approval, argument checks, a time limit and an output cap, and the tests could not run it without systemd. The kernel log collector already covers the kernel part, and the agent's own logs go to the journal through stdout. A future implementation would be a fixed `journalctl --output=json --no-pager` with a cursor file and limits, off by default.
- **HTTP health checks:** built as `http-checks`: operator-listed `http://` endpoints only, IP addresses or `localhost` so that no lookup happens, no TLS, a status line read with strict size and time limits, results as series. This is an exception to point 5 of ADR 0008 in the same way as [ADR 0017](0017-container-names-from-the-runtime-socket.md): it is off by default, the destination is whatever the operator wrote, and the agent sends one fixed request. TLS would need a dependency of tens of thousands of lines; `https://` is refused until a justified one is chosen.
- **Git metadata:** built as `git-changes`: `HEAD` and the reflog of operator-listed repositories, parsed directly. No `git` process and no hook runs. Only the object ids and the time of the last move are read; names, addresses and messages in the reflog are dropped. Reading commit objects needs zlib and is not built.

## Alternatives considered

- **`systemctl` or `journalctl` by name.** Rejected for the reason above; a fixed call may come later.
- **The `zbus` crate for D-Bus.** A large dependency tree, async runtime included, behind a feature that the host agent's closure rule (R9 in [modules](../modules.md)) would force to stay off the default build, and not testable here.
- **A TLS client for HTTPS checks.** Rejected until a minimal one is justified; plain HTTP covers health endpoints on the same host or network.
- **Resolving host names.** A lookup runs in the system resolver and cannot be bounded by a timeout with the standard library.

## Consequences

- **Positive:** more context with no new dependency and no process execution; every new source is opt-in and bounded (8 endpoints, 5 s, 8 KiB, 4 repositories, 64 KiB).
- **Negative:** no failed-unit state, no journald, no HTTPS, no commit ids; the HTTP check sends traffic.
- **Follow-ups:** a bounded `journalctl` source if it is approved; a minimal D-Bus client if a test bus can be provided; zlib for commit objects.
