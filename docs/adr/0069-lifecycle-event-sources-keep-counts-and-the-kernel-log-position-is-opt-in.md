# 0069. Lifecycle event sources keep counts, and the kernel log position is opt-in

- **Status:** Accepted
- **Date:** 2026-12-23
- **Deciders:** Project maintainers

## Context

Three additions react to changes on a host: cgroups that appear and disappear (inotify on the parents of the watched cgroup patterns), process forks, execs and exits (the kernel's process connector), and the position in the kernel log that lets an agent resume after a restart. Each touches data about other people's processes or writes a file, and the first two were measured on a host where the agent runs without root.

Measured on 2026-12-23 on the development host (kernel 7.0.0-44-generic), as an unprivileged user with no capability: a `NETLINK_CONNECTOR` socket was created, bound to the process events group and sent `PROC_CN_MCAST_LISTEN`, the acknowledgement carried error 0, and fork, exec, exit, uid, gid, comm and sid events of every process of the host arrived. In a private network namespace the send was refused with `ECONNREFUSED`. The inotify watch limit of the same host was exhausted by other processes (65,480 of 65,536), so no real cgroup directory event was observed.

## Decision

- **Counts, never identities.** The process source and the cgroup source keep counters (forks, execs, exits, abnormal exits, creations and deletions for each parent of a cgroup pattern, overflows). The process source keeps no pid, name, command line or user. The cgroup source keeps no cgroup name unless `with_names` is asked for, and then at most 16 for each parent.
- **Bounded by construction.** At most 64 watched parents, at most 64 reads for each wake, and the connector's wake is limited to exits with a non-zero status so that a busy host cannot turn every fork into a collection.
- **A wake carries no detail.** The collector that is woken reads the truth in its next round, and the polled schedule stays the reconciliation, as for every source of the watch module.
- **Not started by the agent.** Like the other sources, they are returned by functions and constructors, are not in `standard_sources`, and the agent does not start the hub yet.
- **The kernel log position is opt-in.** `collectors.kernel_log.position_file` is unset by default, so the agent writes nothing until it is configured. It is a small text file written through a staging file and a rename, used only for the same boot, and ignored when damaged.

## Alternatives considered

- **Parse the process events into a feed of pids and names.** Useful for a graph, but it would put a record of every process start of every user in memory by default. It can be added later behind a setting.
- **Write the position file by default under a fixed directory.** The agent has no state directory in its configuration, and creating one would be a decision about the installation, not about the collector.
- **eBPF for process and cgroup lifecycle.** It needs privileges and a toolchain that this host does not have (see ADR 0027), and nothing here needed it.

## Consequences

- **Positive:** the process connector works without privilege on this kernel and its parser is tested with bytes captured from it; a restart can resume the kernel log without replaying old lines.
- **Negative:** whether a subscription without privilege is allowed depends on the kernel, so the `permission_denied` path is only tested on fakes, and the connector under the shipped unit was not run. The cgroup source was **not verified against real inotify events** because of the watch limit. Events lost to a full queue are visible only as an overflow count.
