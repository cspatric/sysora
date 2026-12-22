# 0025. Event-driven sources with polled reconciliation

- **Status:** Accepted
- **Date:** 2026-12-18
- **Deciders:** Project maintainers

## Context

Every collector runs on the agent's interval, so a fault that starts between two rounds is seen up to one interval late, and a shorter interval costs CPU for every source on every round. The kernel can tell a process when something changed: a pressure trigger, a modified cgroup event file, a change of the mount table, a new kernel log record. The brief of milestone M5 asks for those notifications to bring forward a round of the collector that owns the signal, without making the agent depend on them.

Constraints: no `unsafe` (the workspace forbids it), no new dependency (rustix already provides `poll` and inotify behind features), a bounded cost on hosts of 2 to 4 GB, and the rule of [ADR 0011](0011-explicit-data-quality-and-capability-registry.md) that a source that cannot work says so instead of staying silent.

## Decision

We will add `sysora_collectors::watch`: an `EventSource` trait (`arm` opens and registers, `wait` blocks for at most one second) and an `EventHub` that runs each armed source on its own thread and delivers `Trigger { source, collector, at }` through a bounded channel. A full channel drops the trigger and counts it, and a source is limited to one trigger every 250 ms. A trigger carries no state: it only names the collector whose next round should come early, and the collector reads the current state when it runs, so a coalesced or dropped trigger loses nothing.

Polling stays. Every collector keeps its interval, which is the reconciliation of whatever a notification did not deliver, and the agent works the same with no hub. A source that cannot be armed reports `unsupported`, `denied` or `degraded` with a reason and starts no thread.

The sources are a PSI trigger and `POLLPRI` on `/proc/pressure/*`, `POLLPRI` on `/proc/self/mountinfo`, `POLLIN` on `/dev/kmsg`, and inotify on the cgroup event files. Netlink route and link groups and the process connector are not built.

The agent loop uses the hub through the request seam of the scheduling work (`CollectorSet::request` and `Agent::request_collection`): drain the hub at the start of a round, request the collectors named by the triggers, and log the statuses at start. That change belongs with the branch that adds the seam and was not made here, so the hub is a tested library and the agent does not start it yet.

## Alternatives considered

- **One thread with a single `poll` over all descriptors.** Cheaper in threads, but it needs descriptor bookkeeping and a wake-up descriptor for shutdown, and an `eventfd` or a pipe adds code for little. Six threads that sleep in `poll` cost 0.015% of a core on the fixture.
- **Shortening the interval.** Costs a full round of every collector each time and still does not bring detection below the interval.
- **eBPF.** See [ADR 0027](0027-ebpf-not-built-until-it-can-be-compiled-and-run.md).
- **Replacing polling by notifications.** A notification can be lost (a full queue, an overrun, a source that fails), and some state has no notification. Reconciliation keeps a bounded worst case.

## Consequences

- **Positive:** detection of the covered events is bounded by the wake-up and not by the interval; nothing depends on a source working; the cost is bounded and measured.
- **Negative:** a thread for each armed source; the notification mechanisms have limits of their own (the PSI window of an unprivileged process must be a multiple of 2 s on the development host, and the inotify watch limit of a host can be exhausted, which makes the source `degraded`).
- **Follow-ups:** wire the hub into the agent loop with the scheduling seam; measure on a real host with real events (the E4 measurement is a fixture measurement: a pipe wake-up on a fake host); build netlink and the process connector if the need is shown; watch the cgroups below the root, not only its files.
