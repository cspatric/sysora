# Observability

Sysora must observe hosts **without depending on OpenTelemetry** and without requiring application changes. The Hub can export what it receives to an OpenTelemetry collector, as an optional feature that a default build does not contain. The agent has no OpenTelemetry input and no OpenTelemetry output.

> Status. The v0.1 agent implements the procfs, sysfs and cgroup v2 part of this page: thirteen collectors, a bounded in-memory series store, and the detectors that read it. [What the v0.1 agent collects](#what-the-v01-agent-collects) lists every metric it produces. The rest is design intent, and the parts that no code implements are marked Conceptual.

## Data sources

| Source | Signals | In v0.1 |
|---|---|---|
| eBPF (Aya) | Selected events for processes, network, disk, scheduling and latencies | Conceptual. Not built: the build environment has no `bpf-linker`, no `clang` and no privilege to load a program, see [ADR 0027](adr/0027-ebpf-not-built-until-it-can-be-compiled-and-run.md). |
| `/proc`, `/sys`, cgroups v2, PSI | CPU, RSS, memory, pressure, I/O, limits and OOM | Implemented for the host and for cgroups. Per-process data comes from an opt-in scan, off by default, see [The process scan](#the-process-scan). Without it the only RSS is the agent's own. |
| journald, log files | Errors, restarts and application messages | Partly. The kernel log (`/dev/kmsg`) is read by the optional `kernel-log` collector. The optional `journal` collector counts the entries of the journal by priority and by unit, and counts failed and restarted units, from one fixed `journalctl` call, and exists only in a build with the `journal` cargo feature, see [`journal`](#journal) and [ADR 0066](adr/0066-journald-and-d-bus-are-approved-sources-with-bounded-exceptions.md). Application log files are Conceptual, see [ADR 0026](adr/0026-context-sources-beyond-the-kernel.md). |
| systemd | Service states and events | Partly. The optional `units` collector derives running and frozen units from cgroup paths. The optional `systemd-units` collector reads unit states, failures and restart counts from the system bus, and exists only in a build with the `dbus` cargo feature, see [`systemd-units`](#systemd-units) and [ADR 0066](adr/0066-journald-and-d-bus-are-approved-sources-with-bounded-exceptions.md). Signals are Conceptual, except that the `journal` collector counts failed units and scheduled restarts from their journal messages. |
| Docker/containerd, Kubernetes (optional) | Metadata, lifecycle, resources and events | Partly. The container runtime, the orchestrator and the pod, namespace and node names are detected offline. Lifecycle and events are Conceptual. |
| Git, deployment metadata, Tree-sitter | Commits, diffs, code structure, versions | Partly. The optional `git-changes` collector reads the age of the last `HEAD` move. Commits, diffs and code structure are Conceptual. |
| HTTP health checks, native metrics | Availability, latency, service-specific signals | Partly. The optional `http-checks` collector checks listed `http://` endpoints. Native metrics are Conceptual. |
| OTLP/OpenTelemetry, optional SDKs | Traces, exceptions, spans and business context | Partly, and only on the Hub side. With the `otel` feature the Hub exports the findings and incidents it receives as OTLP log records, and the status summary of each host as four gauges, over OTLP/HTTP with JSON, see [the Hub](hub.md#opentelemetry-export). Not built: an OTLP input, traces, spans, SDK enrichment, an OTLP sink in the agent, the export of host series and Protobuf. Delivery to a real collector was not tried, **Verify** |

The sources in this table are read, or will be read, by Sysora's own collectors. **No exporter, collector sidecar, Prometheus or Grafana is needed**; see [Self-contained by design](architecture.md#self-contained-by-design).

Conceptual: the capability check below does not exist yet. The v0.1 agent has no eBPF, so it always takes the fallback branch with procfs, cgroups v2 and PSI, and it reads journald only through the optional `journal` collector.

```mermaid
flowchart LR
  INIT["Agent init"] --> CAP{"eBPF supported<br/>and permitted?"}
  CAP -- yes --> EB["Enable selected eBPF probes"]
  CAP -- no --> FB["Fallback: procfs, cgroups v2, PSI, journald"]
  EB --> CORE["Common pipeline"]
  FB --> CORE
  OTLP["OTLP / SDK input<br/>(optional)"] -. enrich .-> CORE
```

## What the v0.1 agent collects

Once per `agent.interval`, 10 seconds by default, the agent runs its collectors in a fixed order. Each collector reads its files under `paths.proc`, `paths.sys` and `paths.root` and returns samples: a metric name, a value, a timestamp and labels. The samples go into a bounded series store, and the observers read the store. [The agent round](architecture.md#the-agent-round) shows the whole sequence. [Configuration](configuration.md#collectors) lists the file each collector reads and the keys that limit it.

- A collector that fails does not stop the others. It is retried after skipping 1, then 2, then 4 rounds, and so on up to 32, and `sysora status` shows its state.
- A collector whose data source is missing or cannot be read, and that has never worked, is shown as `unavailable` and is not counted as an error. One that worked before and then fails is `degraded`.
- Rates and percentages that need two readings, such as `cpu.usage_percent`, the `*_stall_percent` metrics and every `*_per_second` metric, appear from the second round.
- Samples stay in memory. The recorder, which is off by default, is the exception: it writes the samples of every round to a trace file on the host, see [Recording and replay](recording.md). Only findings and incidents are written as records, to the sinks.

### Collector metrics

Kind is `gauge` for a value that can rise and fall, and `counter` for a total that only grows. Units are those of `sysora-telemetry`. A label column lists the label keys of the series.

| Collector | Metric | Kind | Unit | Labels |
| --- | --- | --- | --- | --- |
| memory | `mem.total_bytes` | gauge | `bytes` |  |
| memory | `mem.available_bytes` | gauge | `bytes` |  |
| memory | `mem.used_percent` | gauge | `percent` |  |
| memory | `swap.total_bytes` | gauge | `bytes` |  |
| memory | `swap.used_bytes` | gauge | `bytes` |  |
| memory | `swap.used_percent` | gauge | `percent` |  |
| vmstat | `vm.oom_kills_total` | counter | `count` |  |
| vmstat | `vm.major_faults_per_second` | gauge | `count_per_second` |  |
| vmstat | `vm.swap_in_pages_per_second` | gauge | `count_per_second` |  |
| vmstat | `vm.swap_out_pages_per_second` | gauge | `count_per_second` |  |
| vmstat | `vm.reclaim_stalls_per_second` | gauge | `count_per_second` |  |
| pressure | `pressure.some_avg10` | gauge | `percent` | `resource` |
| pressure | `pressure.some_avg60` | gauge | `percent` | `resource` |
| pressure | `pressure.some_avg300` | gauge | `percent` | `resource` |
| pressure | `pressure.full_avg10` | gauge | `percent` | `resource` |
| pressure | `pressure.full_avg60` | gauge | `percent` | `resource` |
| pressure | `pressure.full_avg300` | gauge | `percent` | `resource` |
| pressure | `pressure.some_stall_percent` | gauge | `percent` | `resource` |
| pressure | `pressure.full_stall_percent` | gauge | `percent` | `resource` |
| load | `load.1m` | gauge | `count` |  |
| load | `load.5m` | gauge | `count` |  |
| load | `load.15m` | gauge | `count` |  |
| load | `load.per_core_1m` | gauge | `count` |  |
| uptime | `host.uptime_seconds` | gauge | `seconds` |  |
| cpu | `cpu.cores` | gauge | `cores` |  |
| cpu | `cpu.usage_percent` | gauge | `percent` |  |
| cpu | `cpu.user_percent` | gauge | `percent` |  |
| cpu | `cpu.system_percent` | gauge | `percent` |  |
| cpu | `cpu.iowait_percent` | gauge | `percent` |  |
| cpu | `cpu.steal_percent` | gauge | `percent` |  |
| cpu | `cpu.context_switches_per_second` | gauge | `count_per_second` |  |
| cpu | `cpu.procs_running` | gauge | `count` |  |
| cpu | `cpu.procs_blocked` | gauge | `count` |  |
| filesystem | `fs.size_bytes` | gauge | `bytes` | `device`, `fstype`, `mount` |
| filesystem | `fs.avail_bytes` | gauge | `bytes` | `device`, `fstype`, `mount` |
| filesystem | `fs.used_percent` | gauge | `percent` | `device`, `fstype`, `mount` |
| filesystem | `fs.inodes_used_percent` | gauge | `percent` | `device`, `fstype`, `mount` |
| filesystem | `fs.read_only` | gauge | `count` | `device`, `fstype`, `mount` |
| disk | `disk.read_bytes_per_second` | gauge | `bytes_per_second` | `device` |
| disk | `disk.write_bytes_per_second` | gauge | `bytes_per_second` | `device` |
| disk | `disk.read_ops_per_second` | gauge | `count_per_second` | `device` |
| disk | `disk.write_ops_per_second` | gauge | `count_per_second` | `device` |
| disk | `disk.busy_percent` | gauge | `percent` | `device` |
| disk | `disk.queue_depth` | gauge | `count` | `device` |
| disk | `disk.read_latency_seconds` | gauge | `seconds` | `device` |
| disk | `disk.write_latency_seconds` | gauge | `seconds` | `device` |
| tcp | `net.tcp_established` | gauge | `count` |  |
| tcp | `net.tcp_retransmits_per_second` | gauge | `count_per_second` |  |
| tcp | `net.tcp_resets_per_second` | gauge | `count_per_second` |  |
| tcp | `net.tcp_errors_per_second` | gauge | `count_per_second` |  |
| tcp | `net.tcp_retransmit_percent` | gauge | `percent` |  |
| network | `net.rx_bytes_per_second` | gauge | `bytes_per_second` | `interface` |
| network | `net.tx_bytes_per_second` | gauge | `bytes_per_second` | `interface` |
| network | `net.rx_packets_per_second` | gauge | `count_per_second` | `interface` |
| network | `net.tx_packets_per_second` | gauge | `count_per_second` | `interface` |
| network | `net.rx_errors_per_second` | gauge | `count_per_second` | `interface` |
| network | `net.tx_errors_per_second` | gauge | `count_per_second` | `interface` |
| network | `net.rx_dropped_per_second` | gauge | `count_per_second` | `interface` |
| network | `net.tx_dropped_per_second` | gauge | `count_per_second` | `interface` |
| network | `net.link_up` | gauge | `count` | `interface` |
| limits | `kernel.file_handles_percent` | gauge | `percent` |  |
| limits | `kernel.conntrack_percent` | gauge | `percent` |  |
| limits | `kernel.tasks` | gauge | `count` |  |
| limits | `kernel.tasks_percent` | gauge | `percent` |  |
| cgroup | `cgroup.memory_current_bytes` | gauge | `bytes` | `cgroup`, `container` (optional) |
| cgroup | `cgroup.memory_working_set_bytes` | gauge | `bytes` | `cgroup`, `container` (optional) |
| cgroup | `cgroup.memory_limit_bytes` | gauge | `bytes` | `cgroup`, `container` (optional) |
| cgroup | `cgroup.memory_used_percent` | gauge | `percent` | `cgroup`, `container` (optional) |
| cgroup | `cgroup.memory_oom_kills_total` | counter | `count` | `cgroup`, `container` (optional) |
| cgroup | `cgroup.memory_limit_hits_total` | counter | `count` | `cgroup`, `container` (optional) |
| cgroup | `cgroup.cpu_usage_cores` | gauge | `cores` | `cgroup`, `container` (optional) |
| cgroup | `cgroup.cpu_limit_cores` | gauge | `cores` | `cgroup`, `container` (optional) |
| cgroup | `cgroup.cpu_throttled_percent` | gauge | `percent` | `cgroup`, `container` (optional) |
| cgroup | `cgroup.pids_current` | gauge | `count` | `cgroup`, `container` (optional) |
| cgroup | `cgroup.pids_limit` | gauge | `count` | `cgroup`, `container` (optional) |
| cgroup | `cgroup.pids_used_percent` | gauge | `percent` | `cgroup`, `container` (optional) |
| cgroup | `cgroup.pressure_some_avg10` | gauge | `percent` | `cgroup`, `resource`, `container` (optional) |
| cgroup | `cgroup.pressure_full_avg10` | gauge | `percent` | `cgroup`, `resource`, `container` (optional) |
| cgroup | `cgroup.pressure_some_stall_percent` | gauge | `percent` | `cgroup`, `resource`, `container` (optional) |
| cgroup | `cgroup.pressure_full_stall_percent` | gauge | `percent` | `cgroup`, `resource`, `container` (optional) |
| cgroup | `cgroup.memory_high_events_total` | counter | `count` | `cgroup`, `container` (optional) |
| cgroup | `cgroup.pids_limit_hits_total` | counter | `count` | `cgroup`, `container` (optional) |
| cgroup | `cgroup.io_read_bytes_per_second` | gauge | `bytes_per_second` | `cgroup`, `device`, `container` (optional) |
| cgroup | `cgroup.io_write_bytes_per_second` | gauge | `bytes_per_second` | `cgroup`, `device`, `container` (optional) |
| process | `agent.memory_rss_bytes` | gauge | `bytes` |  |
| process | `agent.cpu_percent` | gauge | `percent` |  |
| process | `agent.open_files` | gauge | `count` |  |
| process | `agent.threads` | gauge | `count` |  |
| process | `process.cpu_cores` | gauge | `cores` | `pid`, `start`, `name` |
| process | `process.memory_rss_bytes` | gauge | `bytes` | `pid`, `start`, `name` |
| process | `process.memory_pss_bytes` | gauge | `bytes` | `pid`, `start`, `name` |
| process | `process.memory_growth_bytes_per_second` | gauge | `bytes_per_second` | `pid`, `start`, `name` |
| process | `process.io_read_bytes_per_second` | gauge | `bytes_per_second` | `pid`, `start`, `name` |
| process | `process.io_write_bytes_per_second` | gauge | `bytes_per_second` | `pid`, `start`, `name` |
| process | `process.open_files` | gauge | `count` | `pid`, `start`, `name` |
| process | `process.threads` | gauge | `count` | `pid`, `start`, `name` |
| process | `process.count` | gauge | `count` |  |
| process | `process.scan_coverage_percent` | gauge | `percent` |  |
| process | `process.scan_duration_seconds` | gauge | `seconds` |  |
| process | `process.scan_reads` | gauge | `count` |  |

### What the values mean

A collector never replaces a missing or impossible reading with a number. The rules below say what that looks like in the series, and the capability registry says why.

- **Rates** are the increase of a kernel counter divided by the interval between two readings of it. The interval comes from a monotonic clock that each collector reads at its own turn, so a wall clock step does not change a rate. The wall clock only stamps the samples.
- **A counter that goes backwards**, a reset or a wrap, produces no value for that round and is never replaced by a zero. The series records an interruption with the reason `counter_reset`, and the windows that observers read start after it. The four time columns of `/proc/diskstats` are 32 bit in the kernel's output, so a wrap in one of them is bridged by a modular difference. Any other decrease is a reset.
- **`pressure.some_stall_percent` and `pressure.full_stall_percent`** are the share of the time between two readings in which tasks were stalled, computed from the cumulative `total` that the kernel prints on each pressure line, in microseconds. The `avg10`, `avg60` and `avg300` fields are averages that the kernel smooths over 10, 60 and 300 seconds, so they lag behind a change. The stall share covers only the interval of the agent and follows a change within one round. The kernel documents `total` for "custom time frames" in its [PSI documentation](https://docs.kernel.org/accounting/psi.html). A value above 100 caused by the timing of the two reads is capped at 100, a total that goes backwards is an interruption like any other counter, and a pressure line that prints no `total` has no stall series: the registry lists them as `unsupported`.
- **`pressure.full_*` with `resource="cpu"`** is not emitted at the system level. The kernel documents full CPU pressure as undefined there and prints zeros only for compatibility, so the registry lists the four series as `unsupported`.
- **`net.tcp_retransmit_percent`** is the retransmitted segments divided by the retransmitted plus the first-time data segments (`TCPOrigDataSent` in `/proc/net/netstat`) over the interval. It is emitted only when that sum is at least 100, so a nearly idle host has no value and not a misleading one.
- **`fs.read_only`** is 1 when the options of a mount in `mounts_file` hold `ro` or `emergency_ro`. `/proc/self/mounts` merges the read-only flag of the mount and the one of the superblock, as [`mount(2)`](https://man7.org/linux/man-pages/man2/mount.2.html) describes. ext4 prints `emergency_ro` for a filesystem that an error has made read-only without setting the superblock flag, which, as a comment in the ext4 source says, needs the `s_umount` lock and a proper remount. The kernel prints it since release 6.15: `fs/ext4/super.c` does not print it in 6.14 and does in 6.15. On an older kernel such a filesystem shows no marker in the mount table. The `shutdown` option that ext4 prints for a forced shutdown is not read as read-only.
- **`kernel.file_handles_percent`** has no value when `fs.file-max` is unlimited. A fill level above 100 is reported as read, which is possible when a limit is lowered below the current use.
- **`mem.available_bytes` and `mem.used_percent`** are omitted on a kernel that does not print `MemAvailable`. Total and swap are still reported.
- **`cgroup.memory_working_set_bytes`** and its percentage are omitted when `memory.stat` has no `inactive_file`, because without it the value would be `memory.current`.
- **The `cgroup` label `self`** names the cgroup the agent runs in. When the agent reads the host's tree and that cgroup is the root, which the kernel marks by the absence of `cgroup.events`, the label is `root` and the series cover the whole host.
- **The `container` label** is added to every `cgroup.*` series of a scope when `collectors.cgroup.names` is enabled and the container runtime lists the container. Its value is the container's name, limited to `[A-Za-z0-9][A-Za-z0-9_.-]{0,127}`. The `cgroup` label stays the path and is the identity of the scope. A scope that is not a container, a container that the runtime does not list, and a container whose lookups have all failed so far have no `container` label, and the agent never invents one. A name that was found stays on its series when a later lookup, made for another container, fails. When a lookup fails and a later one succeeds, the series of that scope change identity once, from `cgroup` alone to `cgroup` and `container`, and the new series starts without history. A renamed container keeps its first name until it is recreated. See [`collectors.cgroup.names`](configuration.md#collectorscgroupnames).
- **Cgroup paths that are missing or cut by `max_cgroups`** mark the `cgroup` source degraded, with the reason `not_present` or `limited` and a note that names at most three paths. The series of the other cgroups are still reported. A wildcard that matches nothing is not reported. See [What the cgroup collector reports](configuration.md#what-the-cgroup-collector-reports).
- **Scope.** In a container, load, task counts, `vmstat`, PSI and `meminfo` describe the host unless the runtime virtualizes them, and connection tracking is per network namespace. `cpu.cores` and `load.per_core_1m` count the host's CPUs and not the cgroup quota.
- **Input limits.** A file larger than 8 MiB is refused and marks its collector degraded with the reason `limited`. A number that cannot be a measurement, such as a load average that is not finite or negative, is a parse error. A `statvfs` available count with its top bit set reads as zero available, as `df` does.

### Optional collectors

The collectors above run by default. The ones below are **off by default**. A group of signals joins the default set only when experiment E2 of the [research plan](research-plan.md) shows that its cost is worth it, and that experiment has not run, so each group is opt-in. An operator lists the ones to run in `collectors.optional`, see [`collectors.optional`](configuration.md#collectorsoptional). A collector that is not listed does not run, declares nothing in the capability registry and has no series. A collector that is listed and cannot work says why in the registry: `unsupported` when the host does not have its files, `denied` when the agent may not read them, `degraded` when it works in part. A value that cannot be read is never replaced by a zero.

| Collector | Metric | Kind | Unit | Labels |
| --- | --- | --- | --- | --- |
| memory-depth | `mem.committed_bytes` | gauge | `bytes` |  |
| memory-depth | `mem.commit_limit_bytes` | gauge | `bytes` |  |
| memory-depth | `mem.commit_ratio` | gauge | `ratio` |  |
| memory-depth | `mem.slab_bytes` | gauge | `bytes` |  |
| memory-depth | `mem.slab_reclaimable_bytes` | gauge | `bytes` |  |
| memory-depth | `mem.slab_unreclaimable_bytes` | gauge | `bytes` |  |
| memory-depth | `mem.dirty_bytes` | gauge | `bytes` |  |
| memory-depth | `mem.writeback_bytes` | gauge | `bytes` |  |
| memory-depth | `mem.page_tables_bytes` | gauge | `bytes` |  |
| memory-depth | `mem.hardware_corrupted_bytes` | gauge | `bytes` |  |
| memory-depth | `vm.direct_reclaim_scan_pages_per_second` | gauge | `count_per_second` |  |
| memory-depth | `vm.kswapd_scan_pages_per_second` | gauge | `count_per_second` |  |
| memory-depth | `vm.reclaim_efficiency_percent` | gauge | `percent` |  |
| memory-depth | `vm.workingset_refaults_per_second` | gauge | `count_per_second` |  |
| memory-depth | `vm.compaction_stalls_per_second` | gauge | `count_per_second` |  |
| cpu-cores | `cpu.core_usage_percent` | gauge | `percent` | `cpu` |
| cpu-cores | `cpu.core_softirq_percent` | gauge | `percent` | `cpu` |
| cpu-cores | `cpu.core_steal_percent` | gauge | `percent` | `cpu` |
| cpu-cores | `cpu.core_iowait_percent` | gauge | `percent` | `cpu` |
| cpu-cores | `cpu.busiest_core_percent` | gauge | `percent` |  |
| disk-depth | `disk.discard_bytes_per_second` | gauge | `bytes_per_second` | `device` |
| disk-depth | `disk.discard_ops_per_second` | gauge | `count_per_second` | `device` |
| disk-depth | `disk.discard_latency_seconds` | gauge | `seconds` | `device` |
| disk-depth | `disk.flush_ops_per_second` | gauge | `count_per_second` | `device` |
| disk-depth | `disk.flush_latency_seconds` | gauge | `seconds` | `device` |
| raid | `raid.active` | gauge | `count` | `array` |
| raid | `raid.broken` | gauge | `count` | `array` |
| raid | `raid.disks` | gauge | `count` | `array` |
| raid | `raid.degraded_disks` | gauge | `count` | `array` |
| raid | `raid.failed_members` | gauge | `count` | `array` |
| raid | `raid.sync_progress_percent` | gauge | `percent` | `array`, `action` |
| network-depth | `net.udp_in_errors_per_second` | gauge | `count_per_second` |  |
| network-depth | `net.udp_rcvbuf_errors_per_second` | gauge | `count_per_second` |  |
| network-depth | `net.udp_sndbuf_errors_per_second` | gauge | `count_per_second` |  |
| network-depth | `net.tcp_listen_overflows_per_second` | gauge | `count_per_second` |  |
| network-depth | `net.tcp_listen_drops_per_second` | gauge | `count_per_second` |  |
| network-depth | `net.tcp_timeouts_per_second` | gauge | `count_per_second` |  |
| network-depth | `net.tcp_backlog_drops_per_second` | gauge | `count_per_second` |  |
| network-depth | `net.tcp_abort_on_memory_per_second` | gauge | `count_per_second` |  |
| network-depth | `net.tcp_memory_pressures_per_second` | gauge | `count_per_second` |  |
| network-depth | `net.tcp_rcvq_drops_per_second` | gauge | `count_per_second` |  |
| network-depth | `net.tcp_syncookies_sent_per_second` | gauge | `count_per_second` |  |
| network-depth | `net.ip_in_no_routes_per_second` | gauge | `count_per_second` |  |
| network-depth | `net.ip_in_csum_errors_per_second` | gauge | `count_per_second` |  |
| network-depth | `net.softnet_processed_per_second` | gauge | `count_per_second` |  |
| network-depth | `net.softnet_dropped_per_second` | gauge | `count_per_second` |  |
| network-depth | `net.softnet_time_squeezed_per_second` | gauge | `count_per_second` |  |
| network-depth | `net.softnet_backlog_max` | gauge | `count` |  |
| sockets | `net.tcp_sockets` | gauge | `count` | `state` |
| sockets | `net.tcp_recv_queue_bytes` | gauge | `bytes` |  |
| sockets | `net.tcp_send_queue_bytes` | gauge | `bytes` |  |
| sockets | `net.tcp_recv_queue_max_bytes` | gauge | `bytes` |  |
| sockets | `net.tcp_send_queue_max_bytes` | gauge | `bytes` |  |
| sockets | `net.tcp_accept_queue_max` | gauge | `count` |  |
| sockets | `net.udp_sockets` | gauge | `count` |  |
| sockets | `net.udp_recv_queue_bytes` | gauge | `bytes` |  |
| sockets | `net.udp_recv_queue_max_bytes` | gauge | `bytes` |  |
| conntrack | `net.conntrack_entries` | gauge | `count` |  |
| conntrack | `net.conntrack_insert_failed_per_second` | gauge | `count_per_second` |  |
| conntrack | `net.conntrack_drop_per_second` | gauge | `count_per_second` |  |
| conntrack | `net.conntrack_early_drop_per_second` | gauge | `count_per_second` |  |
| conntrack | `net.conntrack_invalid_per_second` | gauge | `count_per_second` |  |
| units | `unit.count` | gauge | `count` | `kind` |
| units | `unit.populated_count` | gauge | `count` | `kind` |
| units | `unit.template_instances` | gauge | `count` |  |
| units | `unit.user_slices` | gauge | `count` |  |
| units | `unit.frozen_count` | gauge | `count` |  |
| systemd-units | `systemd.units` | gauge | `count` | `state` |
| systemd-units | `systemd.failed_units` | gauge | `count` |  |
| systemd-units | `systemd.restarting_units` | gauge | `count` |  |
| systemd-units | `systemd.failed_units_by_result` | gauge | `count` | `result` |
| systemd-units | `systemd.tracked_units` | gauge | `count` |  |
| systemd-units | `systemd.units_refreshed` | gauge | `count` |  |
| systemd-units | `systemd.restarts_in_window` | gauge | `count` |  |
| systemd-units | `systemd.flapping_units` | gauge | `count` |  |
| systemd-units | `systemd.units_started_recently` | gauge | `count` |  |
| systemd-units | `systemd.unit_failed` | gauge | `count` | `unit` |
| systemd-units | `systemd.unit_restarts` | gauge | `count` | `unit` |
| systemd-units | `systemd.unit_age_seconds` | gauge | `seconds` | `unit` |
| journal | `journal.entries_total` | counter | `count` | `priority` |
| journal | `journal.entries_per_second` | gauge | `count_per_second` |  |
| journal | `journal.unit_entries_total` | counter | `count` | `unit` |
| journal | `journal.unlabeled_entries_total` | counter | `count` |  |
| journal | `journal.unit_failures_total` | counter | `count` |  |
| journal | `journal.job_failures_total` | counter | `count` |  |
| journal | `journal.unit_restarts_total` | counter | `count` |  |
| journal | `journal.malformed_total` | counter | `count` |  |
| journal | `journal.rounds_truncated_total` | counter | `count` |  |
| journal | `journal.cursor_resets_total` | counter | `count` |  |
| sock-diag | `net.tcp_diag_sockets` | gauge | `count` | `state` |
| sock-diag | `net.tcp_diag_recv_queue_bytes` | gauge | `bytes` |  |
| sock-diag | `net.tcp_diag_send_queue_bytes` | gauge | `bytes` |  |
| sock-diag | `net.tcp_diag_recv_queue_max_bytes` | gauge | `bytes` |  |
| sock-diag | `net.tcp_diag_send_queue_max_bytes` | gauge | `bytes` |  |
| sock-diag | `net.tcp_diag_listen_queues_full` | gauge | `count` |  |
| sock-diag | `net.tcp_diag_retransmitting_sockets` | gauge | `count` |  |
| sock-diag | `net.tcp_diag_dropped_total` | counter | `count` |  |
| hardware | `hw.temperature_millicelsius` | gauge | `count` | `sensor` |
| hardware | `hw.edac_corrected_errors_total` | counter | `count` |  |
| hardware | `hw.edac_uncorrected_errors_total` | counter | `count` |  |
| hardware | `hw.thermal_throttle_events_total` | counter | `count` |  |
| hardware | `hw.power_supply_capacity_percent` | gauge | `percent` | `supply` |
| hardware | `hw.power_supply_online` | gauge | `count` | `supply` |
| http-checks | `http.check_up` | gauge | `count` | `endpoint` |
| http-checks | `http.check_status` | gauge | `count` | `endpoint` |
| http-checks | `http.check_latency_seconds` | gauge | `seconds` | `endpoint` |
| git-changes | `git.head_age_seconds` | gauge | `seconds` | `repo` |
| git-changes | `git.head_detached` | gauge | `count` | `repo` |
| kernel-log | `kernel.log_records_total` | counter | `count` |  |
| kernel-log | `kernel.log_dropped_total` | counter | `count` |  |
| kernel-log | `kernel.log_malformed_total` | counter | `count` |  |
| kernel-log | `kernel.log_events_unreported_total` | counter | `count` |  |
| kernel-log | `kernel.log_oom_kills_total` | counter | `count` |  |
| kernel-log | `kernel.log_block_io_errors_total` | counter | `count` |  |
| kernel-log | `kernel.log_filesystem_errors_total` | counter | `count` |  |
| kernel-log | `kernel.log_hardware_errors_total` | counter | `count` |  |
| kernel-log | `kernel.log_segfaults_total` | counter | `count` |  |
| kernel-log | `kernel.log_lockups_total` | counter | `count` |  |
| kernel-log | `kernel.log_allocation_failures_total` | counter | `count` |  |

#### memory-depth

Reads `/proc/meminfo` and `/proc/vmstat` and reports the memory that the default `memory` collector leaves out. The cost class is C0 by its sources, two small procfs files; the collector has not been timed on its own. The definitions below are the kernel's, from [`proc.rst`](https://docs.kernel.org/filesystems/proc.html) for `/proc/meminfo`, from the `memory.stat` section of [`cgroup-v2.rst`](https://docs.kernel.org/admin-guide/cgroup-v2.html) for the reclaim counters, which `/proc/vmstat` prints under the same names for the whole system (`mm/vmstat.c`), and from [`transhuge.rst`](https://docs.kernel.org/admin-guide/mm/transhuge.html) for `compact_stall`.

| Metric | Source | What the kernel says |
| --- | --- | --- |
| `mem.committed_bytes` | `Committed_AS` | The memory presently allocated on the system: the sum of what processes have allocated, "even if it has not been used by them as of yet". |
| `mem.commit_limit_bytes` | `CommitLimit` | The memory that can be allocated, from `vm.overcommit_ratio`. "This limit is only adhered to if strict overcommit accounting is enabled (mode 2 in `vm.overcommit_memory`)". |
| `mem.commit_ratio` | `Committed_AS` over `CommitLimit` | Computed by the agent, and it can be above 1. It says how close the kernel is to refusing allocations only when `vm.overcommit_memory` is 2. In mode 0 and mode 1 the limit is not enforced, and a ratio above 1 is normal. There is no value when `CommitLimit` is 0. |
| `mem.slab_bytes`, `mem.slab_reclaimable_bytes`, `mem.slab_unreclaimable_bytes` | `Slab`, `SReclaimable`, `SUnreclaim` | The in-kernel data structures cache, the part "that might be reclaimed, such as caches", and the part "that cannot be reclaimed on memory pressure". A steady rise of the unreclaimable part is kernel memory that reclaim cannot give back. |
| `mem.dirty_bytes`, `mem.writeback_bytes` | `Dirty`, `Writeback` | Memory "waiting to get written back to the disk" and memory "actively being written back". |
| `mem.page_tables_bytes` | `PageTables` | Memory consumed by userspace page tables. |
| `mem.hardware_corrupted_bytes` | `HardwareCorrupted` | RAM that the kernel identifies as corrupted. The kernel prints the line only when it is built with `CONFIG_MEMORY_FAILURE` (`fs/proc/meminfo.c`), and the series is `unsupported` on a kernel that does not. |
| `vm.direct_reclaim_scan_pages_per_second` | `pgscan_direct` | Pages scanned by direct reclaim, which runs in the context of the task that needs memory. A task that does this waits for it. |
| `vm.kswapd_scan_pages_per_second` | `pgscan_kswapd` | Pages scanned by the background reclaim thread. |
| `vm.reclaim_efficiency_percent` | `pgsteal_*` over `pgscan_*` | Computed by the agent: the pages reclaimed by kswapd and direct reclaim, divided by the pages they scanned, over the interval. A low share while the scan rate is high means that reclaim works hard and frees little. It has no value when fewer than 100 pages were scanned in the interval, so an idle host has no value and not a misleading one, and it is capped at 100. |
| `vm.workingset_refaults_per_second` | `workingset_refault_anon` plus `workingset_refault_file` | Refaults of pages that were evicted earlier: memory that reclaim took and the workload needed again. On a kernel before 5.9 the single `workingset_refault` counter is used. |
| `vm.compaction_stalls_per_second` | `compact_stall` | How often a process stalled to run memory compaction so that a huge page could be used. |

A field or a counter that the kernel does not print is reported as `unsupported` with the reason `not_present`, one signal at a time. A missing or unreadable `/proc/vmstat` marks the five `vm.*` series of this collector `unsupported` or `denied`, and the `mem.*` series are still reported. A `meminfo` without any of the known fields is a parse error and the collector is `degraded`. A `vmstat` counter that goes backwards is an interruption of its series, like every other counter. The `vm.*` series appear from the second round.

#### cpu-cores

Reads the `cpuN` lines of `/proc/stat` and reports one share of the interval per core, the way the default `cpu` collector reports it for the whole host. The cost class is C0 by its source. It has not been timed on its own, and the file grows with the number of cores. The columns are those of [`proc.rst`](https://docs.kernel.org/filesystems/proc.html), section 1.7, in `USER_HZ` units.

| Metric | Meaning |
| --- | --- |
| `cpu.core_usage_percent` | The share of the interval that the core spent neither idle nor waiting for I/O: `user`, `nice`, `system`, `irq`, `softirq` and `steal` over all columns. It counts `iowait` as idle time, as the aggregate `cpu.usage_percent` does. |
| `cpu.core_softirq_percent` | The share spent servicing softirqs. A high value on one core while the others are low is how network receive work, which a single queue handles on one core, shows up. |
| `cpu.core_steal_percent` | The share that the kernel documents as "involuntary wait": time that a hypervisor gave to something else. |
| `cpu.core_iowait_percent` | The share that the core was idle while a task that it had run waited for I/O. The kernel documents it as unreliable, see below. |
| `cpu.busiest_core_percent` | The highest `cpu.core_usage_percent` over all cores, without a label. It is one series however many cores the host has, so a rule can watch for a single saturated core while the aggregate stays low. |

`cpu.core_iowait_percent` is the one series of the table that the kernel documents as not reliable in `/proc/stat`. It says that a CPU does not wait for I/O itself and runs another task, that for a multi-core CPU the value of each CPU "is difficult to calculate" because the task that waits is not running on any CPU, and that the value can decrease. Read it as a hint, for example one core at a high `iowait` while the others are idle, and not as a measure of how much I/O the host waits for. A core whose `iowait` counter goes backwards leaves out only this series for the round and records an interruption of it: a decrease is never turned into a zero, and the other series of the core and `cpu.busiest_core_percent` are not affected. The series is limited by `max_cpus` like the others, so there are at most four series for each core, 128 at the default. `cpu.iowait_percent` of the default collector is the aggregate and carries the same caveat.

The label `cpu` is the core number. At most `collectors.cpu_cores.max_cpus` cores, the lowest numbered ones, get labeled series, 32 by default, and `0` keeps only `cpu.busiest_core_percent`. When the host lists more cores than that, the collector is `degraded` with the reason `limited` and a detail that gives both numbers, and the busiest core still covers all of them. At most 4,096 `cpuN` lines are read, which is also reported as `limited`. A core that goes offline is not listed in `/proc/stat`, so its series stop and are dropped when they go stale. When it returns, its series start again from the second round. A core whose counters go backwards is an interruption of its series and of `cpu.busiest_core_percent`, and the other cores are still reported. A file without a `cpuN` line, or with a line that has fewer than four counters or a counter that is not a number, is a parse error. Every series appears from the second round.

#### disk-depth

Reads `/proc/diskstats` once more and reports the discard and flush fields that the default `disk` collector leaves out. It selects devices with the keys of [`collectors.disk`](configuration.md#collectorsdisk), so the two collectors describe the same disks. The cost class is C0 by its source, and it has not been timed on its own. The fields are those of [`iostats.rst`](https://docs.kernel.org/admin-guide/iostats.html): 12 to 15 for discards (completed, merged, sectors, milliseconds) and 16 and 17 for flushes (completed, milliseconds).

| Metric | Meaning |
| --- | --- |
| `disk.discard_bytes_per_second` | Sectors discarded, at 512 bytes each, per second. |
| `disk.discard_ops_per_second` | Discards completed per second. |
| `disk.discard_latency_seconds` | The time spent in discards divided by the discards completed in the interval. There is no value in an interval without a completed discard. |
| `disk.flush_ops_per_second` | Flush requests completed per second. The kernel says that the block layer combines flush requests and runs at most one at a time, so this counts the flushes that the disk executed, and that they are "not tracked for partitions". |
| `disk.flush_latency_seconds` | The time spent in flushes divided by the flushes completed in the interval. |

The devices that print fewer than 18 fields have no discard counters, and those that print fewer than 20 have no flush counters. When no selected device has them, the three discard series, or the two flush series, are `unsupported` with the reason `not_present`, and nothing is reported in their place. The time columns are 32 bit in the kernel's output, so a wrap is bridged as in the default collector, and any other decrease is a reset that interrupts the series of that group on that device. A device that has discard fields and no flush fields reports the first group only. Every series appears from the second round.

#### raid

Reads `/proc/mdstat`, the status of the Linux software RAID driver. The file exists when the `md` driver is present. A host without it has this collector `unsupported`, and that is the normal state of most hosts. A host with the driver and no array reports no series and the collector is `available`. The format is the one that `md_seq_show` and `status_resync` print in `drivers/md/md.c`, with the device status of `raid1.c`, `raid5.c` (which also serves RAID 6) and `raid10.c`; the tests use that format and no real array, so the collector was **not verified on a host with an array**. The cost class is C0 by its source.

| Metric | Meaning |
| --- | --- |
| `raid.active` | 1 when the array is `active`, 0 when it is `inactive` or `broken`. A read-only array is active. |
| `raid.broken` | 1 when the kernel prints `broken`, the state it sets when the array cannot work with the devices that are left. |
| `raid.disks` | The first number of `[n/m]`, the devices that the array is configured for. |
| `raid.degraded_disks` | `n` minus `m`. The kernel prints `m` as the configured devices minus the degraded ones, so a non-zero value is a missing or failed device. |
| `raid.failed_members` | The members flagged `(F)`, which the kernel prints for a faulty device. |
| `raid.sync_progress_percent` | The progress of a `resync`, `recovery`, `reshape` or `check`, from the percentage on the progress line, with the label `action`. Absent when nothing runs. `resync=PENDING`, `resync=DELAYED` and the `REMOTE` forms print no percentage, so they have no value. |

An array of a level that prints no `[n/m]`, such as RAID 0 or linear, has no `raid.disks` and no `raid.degraded_disks`, and an inactive array has none either. The label `array` is the name of the array, limited to letters, digits, `_` and `-`, 32 bytes at most. At most 64 arrays are reported, and more are marked `limited`. An entry that cannot be read, such as an unknown state, marks the collector `degraded` with the reason `malformed` and the other arrays are still reported. A file that does not start with the `Personalities` line is a parse error.

#### units

Derives the state of systemd units from the cgroup v2 tree under the cgroup root, with no D-Bus call and no `systemctl`. Every directory is a cgroup, and systemd names them after the unit, so the suffix gives the kind: `service`, `scope`, `slice`, `socket` or `mount`, and anything else is `other`. `unit.count` and `unit.populated_count` have one series for each kind, from the `populated` flag of the unit's `cgroup.events` ([`cgroup-v2.rst`](https://docs.kernel.org/admin-guide/cgroup-v2.html)). `unit.template_instances` counts services with a `@` in the name (`getty@tty1.service`), `unit.user_slices` the `user-<uid>.slice` directories under `user.slice` (no user id is reported), and `unit.frozen_count` the cgroups with `frozen 1`. A host without cgroup v2 is `unsupported`. On the development host (systemd, cgroup v2) it counted 87 services, 77 scopes and 12 slices, and all 87 services were populated. The walk is breadth first, at most 6 levels deep and at most `max_units` directories (default 1024, limits 1 to 8192, see [`collectors.units`](configuration.md#collectorsunits)); a larger tree marks the round `degraded` with the reason `limited` and the counts are partial. **What this cannot see:** a unit that is stopped, failed or never started has no cgroup, so failed units, restart counts and the exit status are not visible from the tree, and a restart shows only as a service whose `populated` flag changes. Those states are read by the optional [`systemd-units`](#systemd-units) collector, which needs the `dbus` cargo feature. Names are used only to classify and are never reported.

#### systemd-units

Asks the systemd manager, over the D-Bus system bus, for the units that it has loaded, and reads three properties of a bounded set of services. The client is the `sysora-dbus` crate: a hand written subset of the wire protocol over a Unix socket (`EXTERNAL` authentication, the marshalling that `ListUnits` and `Properties.Get` need), with no async runtime and no dependency besides `rustix` and `thiserror`. It is compiled in only with the `dbus` cargo feature, which is off by default. A build without it lists `systemd-units` as `unsupported` with the reason `not_present` and says that the build lacks the feature, and the configuration stays valid. No published build enables the feature yet; build with `cargo build --features dbus`. The cost class is C3: the read depends on another process answering, so the only bound is the `timeout`.

Every round opens one connection, calls `org.freedesktop.systemd1.Manager.ListUnits` (all the units that are currently loaded), and then reads `NRestarts`, `Result` and `ActiveEnterTimestamp` with `org.freedesktop.DBus.Properties.Get` for up to `max_property_units` services. The services that are `failed`, `activating` or in the `auto-restart` sub state are read first, and the other loaded services are read in rotation, so every service is visited within a bounded number of rounds, about `services / max_property_units` when few services are failed. The client calls only the methods on a fixed list, which is checked again before anything is written to the socket, see [Security](security.md). `NRestarts` exists since systemd 235, where the counter of automatic restarts was added to services (the `NEWS` file of systemd 255 on the development host says so); on an older manager the restart series are absent.

| Metric | Meaning |
| --- | --- |
| `systemd.units` | The loaded units by `ActiveState`, in the label `state`: `active`, `reloading`, `inactive`, `failed`, `activating`, `deactivating`, `maintenance`, `refreshing`, and `other` for a state that the agent does not know. All nine series are present in a complete round, with zeros. |
| `systemd.failed_units` | The units in the `failed` state. |
| `systemd.restarting_units` | The units whose sub state is `auto-restart`, that is, waiting to be restarted by `Restart=`. |
| `systemd.failed_units_by_result` | The failed units by the `Result` of the service, in the label `result`: `exit-code`, `signal`, `core-dump`, `timeout`, `watchdog`, `start-limit-hit`, `resources`, `protocol`, `oom-kill`, `skipped` and `success`; `other` for a value outside that list, `unknown` for a service whose `Result` was not read in this round, and `not_service` for a unit that is not a service. Only the values that occur are present. |
| `systemd.tracked_units` | The services whose restart counter is followed. |
| `systemd.units_refreshed` | The services whose properties were read in this round. |
| `systemd.restarts_in_window` | The increase of `NRestarts` over the window `flap_window`, summed over the followed services that have at least two readings inside it. It is absent while no service has two readings in the window, which includes the first round, and it is not a zero. |
| `systemd.flapping_units` | The services whose increase in the window is at least `flap_restarts`. It is present and absent with `systemd.restarts_in_window`. |
| `systemd.units_started_recently` | The followed services whose `ActiveEnterTimestamp` is inside the window, so a service that was just deployed or restarted by hand shows even though `NRestarts` did not move. |
| `systemd.unit_failed`, `systemd.unit_restarts`, `systemd.unit_age_seconds` | Only when `unit_names` is true: for each failed, auto-restarting or flapping unit, 1, its `NRestarts` and the seconds since it became active, in the label `unit`. At most `max_named_units` units, those with the largest increase first and then by name, and a name is reported only when it is printable ASCII of at most 128 bytes. |

Unit names are untrusted text that the operator may consider sensitive, so they are labels only when `unit_names` is true. Without it the failures are counts, and by `Result` they still say what kind of failure it is.

The bounds, all of them settings of [`collectors.systemd_units`](configuration.md#collectorssystemd_units): one deadline of `timeout` (default 2 s) covers the connection, the list and every property read of the round; a message larger than 8 MiB is refused when its 16 byte header is read, before the body is; the list keeps at most `max_units` units (default 4096) and the round is `degraded` with the reason `limited` when the manager lists more, and the census is then partial; at most `max_property_units` services are read (default 64, which is 192 calls, sent in batches of 16 services); at most `max_tracked_units` services are followed (default 1024) with at most 32 readings each, which is below 1 KiB for each service, an estimate from the size of the types and not a measurement, so about 1 MiB at the default and 4 MiB at the limit. Failed services that do not fit in `max_property_units`, and services that do not fit in `max_tracked_units`, are counted in the `limited` detail and not hidden.

States. A socket that does not exist, or a bus that has no systemd on it, is `unsupported` with the reason `not_present`. A refused `EXTERNAL` authentication is `denied`. A deadline is `stuck` with the reason `deadline_exceeded`. A reply that is not valid D-Bus is `degraded` with the reason `malformed`. A bus that refuses the property reads (`AccessDenied`) leaves the census in place, marks the round `degraded` with the reason `permission_denied` and marks `systemd.restarts_in_window` and `systemd.flapping_units` as `denied`. A service that disappears between the list and the read is skipped. A counter that goes down, or a clock that goes back, starts a new history for that service.

What was measured. On the development host (systemd 255, a user without root) the system bus socket `/run/dbus/system_bus_socket` is `srw-rw-rw-`, the connection and `ListUnits` worked unprivileged, and the 1,008 loaded units were 752 active, 1 failed and 255 inactive, the same counts as `systemctl list-units --all`. The three properties of 48 services were all readable without privilege. Three rounds of the collector on that bus took 37, 40 and 43 ms in a **debug** build, each with 15 to 17 samples, and followed 64, 127 and 189 services, because 64 are read each round; a release build was not timed. The restart series were all zero, since no service of that host was restarting, so **the flapping logic was verified on a fake bus and not on a service that really flaps**. The fake bus tests cover the census, the failures, the windows, the caps, the refused reads, a missing socket, a bus without systemd, a refused authentication, a bus that never answers and bytes that are not a message.

What it cannot see. Only the system manager: the user managers of each login are separate buses. Only loaded units are listed, so a unit file that was never started is not counted. `NRestarts` counts the automatic restarts of `Restart=`, and a restart by hand moves only `ActiveEnterTimestamp`. A failure is reported by its `Result` category and not by its exit status or signal. The collector runs under the shipped systemd unit only if the socket is visible to the unit and `AF_UNIX` is allowed, which that unit does, but it was **not run under that unit or in a container**: **Verify**, see [The system bus](deployment.md#the-system-bus).

#### journal

Counts the entries of the systemd journal from one fixed `journalctl` call each round, and reads no message text unless it is asked to. It is compiled in only with the `journal` cargo feature, which is off by default. A build without it lists `journal` as `unsupported` with the reason `not_present` and says that the build lacks the feature, and the configuration stays valid. No published build enables the feature yet; build with `cargo build --features journal`. The cost class is C3: every round starts a process and waits for it, so the only bound on the read is the `timeout`. Starting a process is the one exception that [ADR 0066](adr/0066-journald-and-d-bus-are-approved-sources-with-bounded-exceptions.md) makes to the rule that the agent starts none, and [Security](security.md) lists what the call can and cannot do.

The call. The program is the first path of `executables` (default `/usr/bin/journalctl` and `/bin/journalctl`) that is an executable file; `PATH` is never searched. The arguments are fixed and built from validated settings only: `--no-pager --output=json --output-fields=PRIORITY,_SYSTEMD_UNIT,MESSAGE_ID`, with `,MESSAGE` added only when `capture_messages` is true, `--directory=<path below paths.root>` only when `directory` is set, and then `--lines=1` or `--after-cursor=<cursor>`. The cursor comes from the journal itself and is used only when it is 1 to 512 bytes of letters, digits, `=`, `;` and `_`. The environment is empty except for `LC_ALL=C`, there is no shell, and standard input is closed. `--output-fields=` exists since systemd 236 (its `NEWS` file says so); a `journalctl` that does not know it exits with an error and the collector is `degraded` with the reason `faulted`, which was **not run** against such a version.

Counting. The first round asks for the last entry only and saves its cursor. It counts nothing, so what is already in the journal is not reported as new. Every later round asks for the entries after the saved cursor, so each entry is counted once. The counters start at zero when the agent starts, and the cursor is kept in memory only, so the entries written while the agent was not running are never counted. `journal.entries_per_second` is the number of entries counted in a round divided by the monotonic time since the previous round. It is absent in the first round, in a round that did not read everything (a limit, the timeout or a refused position) and in the round after one, and a step of the wall clock does not change it.

| Metric | Meaning |
| --- | --- |
| `journal.entries_total` | Entries counted, by `priority`: `emerg`, `alert`, `crit`, `err`, `warning`, `notice`, `info`, `debug`, and `none` for an entry without a usable `PRIORITY`. All nine series are present in every round, with zeros. |
| `journal.entries_per_second` | The rate described above. |
| `journal.unit_entries_total` | Only when `unit_labels` is true: entries by the unit that wrote them (`_SYSTEMD_UNIT`), in the label `unit`. A name is a label only when it is printable ASCII of at most 128 bytes and fewer than `max_units` (default 16) different names have been seen before it. Every other entry is counted in the next row. |
| `journal.unlabeled_entries_total` | Only when `unit_labels` is true: entries with no unit, with a name that is not printable, or with a name that did not fit in `max_units`. |
| `journal.unit_failures_total` | Entries that carry the `MESSAGE_ID` that systemd gives to a failed unit, `d9b373ed55a64feb8242e02dbe79a49c`. |
| `journal.job_failures_total` | Entries that carry the `MESSAGE_ID` of a failed job, `be02cf6855d2428ba40df7e9d022f03d`. |
| `journal.unit_restarts_total` | Entries that carry the `MESSAGE_ID` of a scheduled automatic restart, `5eb03494b6584870a536b337290809b3`. |
| `journal.malformed_total` | Lines of the output that are not a valid entry, or longer than 64 KiB, which were skipped. |
| `journal.rounds_truncated_total` | Rounds that ended at `max_entries_per_round` or at `max_output_bytes`. |
| `journal.cursor_resets_total` | Times that the journal refused the saved position and the agent dropped it. |

The three identifiers were compared with the catalog that systemd installs on the development host (`/usr/lib/systemd/catalog/systemd.catalog`) and with real entries of its journal. The failures and the restarts are counted from the identifier and not from the text of the message, so no message text is read to produce them.

The bounds, all of them settings of [`collectors.journal`](configuration.md#collectorsjournal): one wall-clock deadline of `timeout` (default 3 s) covers the whole call, and the child is killed and waited for when it passes. At most `max_entries_per_round` entries (default 2000) are counted in a round and at most `max_output_bytes` (default 4 MiB) are read. When either limit is reached the child is killed, the saved position stays after the last entry that was counted, the next round goes on from there, the round is `degraded` with the reason `limited`, and `journal.rounds_truncated_total` grows. The entry after the limit is not consumed, so a round that ends exactly at the limit is not truncated. A line over 64 KiB is skipped and counted as malformed, an entry has at most 64 fields, and the text of standard error is kept to 4 KiB, read while the output is, so a child that fills either pipe cannot block the agent. At the defaults the agent counts at most 2000 entries a round, which is 200 entries a second at the interval of 10 s, and a journal that is written faster than that is read late and not skipped. The memory in use is one line of at most 64 KiB, the table of at most `max_units` unit names, and the captured messages below.

States. No listed path that is an executable file: `unsupported` with the reason `not_present`. A non-zero exit whose standard error holds `Permission denied` or `Operation not permitted`: `denied` with the reason `permission_denied`. A host with no journal files (`No journal files were found`) and nothing read: `unsupported` with `not_present`. A call that read nothing before the timeout: `stuck` with `deadline_exceeded`, and one that read some entries before it was killed is `degraded` with the same reason and keeps what it counted. Any other non-zero exit, or an end by a signal: `degraded` with the reason `faulted`. A saved position that the journal refuses (`Failed to seek to cursor`) is dropped and counted in `journal.cursor_resets_total`, the round is `degraded` with `limited`, and the next round starts again from the last entry of the journal, so the entries in between are not counted. A user that sees only its own messages (the hint `not seeing messages from other users`) is `degraded` with `limited`, and the detail names the groups `systemd-journal` and `adm`. Standard error is searched for these four phrases and is never stored, logged or put in an error. The environment sets `LC_ALL=C` so that the phrases do not change with the locale, but the match is on the text of `journalctl` and a version that words them differently falls back to `degraded` with `faulted`.

Message text. It is off by default: the argument list has no `MESSAGE` field, so `journalctl` does not print it, and nothing in the collector keeps it. With `capture_messages = true` the call also asks for `MESSAGE`, and the text of each entry whose priority number is at most `capture_max_priority` (default 3, `err`; the highest value accepted is 5, `notice`) goes through [`sysora-redact`](security.md#privacy), which reads its first 4096 bytes only. Control characters become spaces, the result is cut to `message_bytes` (default 256) on a character boundary, and at most `max_messages_per_round` (default 8) are kept in a round; the others are counted in the priority counters and dropped. A captured message is a host event with the source `journal` and the kind `journal_entry`, and the fields `priority`, `unit` (only when printable), `entry_micros` (the time of the entry in microseconds since the epoch, when it has one), `redactions` (how many values the redactor replaced) and `message`. The collector set hands it over in `CollectionReport.events`, and the agent logs it at `info` with its fields, as it does for the kernel log; no detector reads it yet. A captured message therefore reaches the agent's own log, which under systemd is the journal again, and that is why the highest priority accepted is `notice`: the agent writes at `info`, and a higher limit would read its own lines back. The redactor removes what its patterns recognise and nothing else, so a value that they do not know stays in the log in clear. That is why capture is a separate switch and is off.

What was measured. On the development host (systemd 255, a persistent journal under `/var/log/journal`, a user without root who is in the `adm` group) `journalctl -n 1` with the fixed output fields took about 25 ms of wall time, and 2,000 entries took about 0.72 s and 786,498 bytes, about 393 bytes an entry. That is below the default `timeout` of 3 s by a factor of four, so a slower disk or a larger journal can reach it. Four rounds of the collector against that journal took 30, 68, 26 and 13 ms in a **debug** build, with 16 to 18 samples each; a release build was not timed. Between the rounds three messages were written with `logger` (one `err`, one `warning`, one `info`), and two more `warning` entries came from the user manager in that time. The collector counted `err` 1, `warning` 3 and `info` 1, the same as the entries that `journalctl --since` printed for that window, four of them attributed to `user@1000.service` and one to no unit. No unit failed in that window, so the three signal counters stayed at 0 in the timed run: **their counting was verified with fake `journalctl` scripts and by checking that entries with the three identifiers exist in the journal of that host, and not by watching a failure happen.** The fake scripts also cover the first round, counting each entry once across rounds and across a new collector, the entry limit and the output limit with the child killed and reaped, a child that hangs, a failing, a denied and a missing `journalctl`, a refused cursor, lines that are not entries, a flood on standard error, the exact arguments and the cleared environment, and message capture with its limits.

What it cannot see. Entries written before the first round or while the agent was not running, since the position is kept in memory only. Entries that journald dropped under its rate limit, or that rotation or vacuum removed before a round read them. Entries that the user may not read: the system journal needs the group `systemd-journal` or `adm`, or root. Which unit failed: systemd writes the message of a failed unit as its first process, so the `_SYSTEMD_UNIT` of that entry is `init.scope` and the name of the failed unit is in the field `UNIT`, which the call does not ask for. A failure is therefore counted and not attributed, and the [`systemd-units`](#systemd-units) collector is the one that names failed units. The collector under the shipped systemd unit needs the journal group and a `journalctl` that runs inside the unit's sandbox, and the container image has no `journalctl`; neither was run here: **Verify**, see [The journal](deployment.md#the-journal).

#### hardware

Reads the sensors that Linux exposes through sysfs, each optional: `hwmon` temperatures (`temp<N>_input`, in thousandths of a degree Celsius as [`sysfs-interface.rst`](https://docs.kernel.org/hwmon/sysfs-interface.html) defines them) and thermal zones (`thermal_zone*/temp`, [`sysfs-api.rst`](https://docs.kernel.org/driver-api/thermal/sysfs-api.html)) as `hw.temperature_millicelsius` with the label `sensor`, which is the chip and the sensor label or `zone/<type>`; the corrected and uncorrected error counts of the memory controllers (`edac/mc*/ce_count`, `ue_count`, [`edac.rst`](https://docs.kernel.org/driver-api/edac.html)); the sum of `core_throttle_count` over the CPUs that have `thermal_throttle`, which is a counter of thermal throttling events; and the capacity and the online state of power supplies (`class/power_supply`, a capacity over 100 is not reported). Sysora's unit set has no temperature unit, so the temperature is a `count` of millidegrees. A host with none of these files, which is common in a virtual machine, has the collector `unsupported`. At most 64 sensors and 16 supplies are read, and a sensor that cannot be read, or that reads a negative value, gives no value and marks the round `degraded`. SMART data is **not read**: it needs a privileged device ioctl and has no read-only sysfs path. The tests use fake trees. The collector also ran once on the development host (a laptop with coretemp, a fan controller chip, an NVMe drive, thermal zones and a battery), where it reported the sensors and the battery, and the values were of the order that the chips report; it was not compared against another tool and the EDAC and throttling files of a server were not seen. A host without them has them `unsupported`.

#### http-checks

Checks the endpoints that the operator lists, and nothing else. For each one it opens a TCP connection, sends one `GET` with `Connection: close` and reads only the status line (at most 8 KiB are read). The client is the standard library's `TcpStream`: there is **no TLS**, so only `http://` URLs are accepted, and no redirects are followed. The host must be an IP address or `localhost`, so no name lookup is ever made (a lookup cannot be bounded in time), the URL may have no user information, query or fragment, and the path is printable ASCII. At most 8 endpoints with unique names are allowed and each has a timeout of at most 5 s (default 1 s); the endpoints run in parallel, so a round takes at most the longest timeout. `http.check_up` is 1 for a status below 400 and 0 for any other status or when the connection fails or times out, because an endpoint that is down is a measurement and not a missing value. `http.check_status` and `http.check_latency_seconds` (connect, send and the status line) exist only when a status line was read. An answer that is not an HTTP/1.x status line gives no value and marks the round `degraded`. This is the one collector that makes a network connection, an exception to [ADR 0008](adr/0008-cloud-native-agent-contract.md) that [ADR 0026](adr/0026-context-sources-beyond-the-kernel.md) records; it is off by default and sends nothing but the request above to the addresses listed. Tested against local listeners only.

#### git-changes

Reads the Git metadata of the repositories that the operator lists, directly from the files, without running `git` and without hooks. It reads `HEAD` (4 KiB at most) and the last 64 KiB of `logs/HEAD`, the reflog that Git writes when `HEAD` moves (a commit, checkout, pull or reset). `git.head_age_seconds` is the time since the last move, which is the best evidence that a deploy or a change preceded an incident, and `git.head_detached` is 1 when `HEAD` is an object id and not a branch. At most 4 repositories are listed, by absolute path under the host root; a bare repository is read in place. A reflog line holds the committer's name and address and the action message; only the two object ids and the time are parsed, and the rest is dropped and never stored, in line with the data classes of [ADR 0015](adr/0015-model-providers-data-classes-and-egress.md): commit messages and author names are not collected. A repository without a reflog reports only `git.head_detached`. **Not built:** reading commit objects, which are zlib compressed and need an inflate dependency, so there are no commit ids, files changed or version tags. The time of the last move is the reflog's, which a clone does not carry.

#### kernel-log

Reads `/dev/kmsg`, the kernel ring buffer, and turns the lines that mean a fault into typed events and counters. The record format is the one of the [`dev-kmsg` ABI](https://www.kernel.org/doc/Documentation/ABI/testing/dev-kmsg): one record per `read`, `priority,sequence,microseconds,flags;message`, then optional ` KEY=value` lines, with every byte below `0x20` or above `0x7e` and every backslash escaped as `\xHH`. The device is opened read-only and non-blocking. An empty buffer returns `EAGAIN`, which ends the round, and an overrun returns `EPIPE`, after which the reader goes on at the oldest record that is left. Records that the kernel overwrote before the agent read them are counted in `kernel.log_dropped_total` from the gap in the sequence numbers.

The device is read only when `kernel-log` is listed in `collectors.optional`. A kernel with `kernel.dmesg_restrict=1` refuses the open with `EPERM` to a process without `CAP_SYSLOG`, and the collector is then `denied` with the reason `permission_denied`; it does not fall back to anything else, and a process that gains the permission is read at its next retry. A host without the device, such as a container that does not mount it, has the collector `unsupported`. On the development host of this project `dmesg_restrict` is 1, so only the denied path ran against a real kernel. The parsing of the events below was **not verified against a live kernel log**: the tests feed it the message formats that the kernel sources print, from `mm/oom_kill.c`, `block/blk-mq.c`, `fs/ext4`, `fs/xfs`, `fs/btrfs`, `kernel/watchdog.c`, `kernel/hung_task.c`, `kernel/rcu`, `arch/x86/kernel/traps.c`, `arch/x86/kernel/cpu/mce` and `drivers/edac`, and a wording that changed in a kernel version that the tests do not cover is simply not recognized.

The first round opens the device at its end, so a restart of the agent does not replay old lines. The position is the pair of the boot identifier (`/proc/sys/kernel/random/boot_id`) and the sequence number. A new boot identifier forgets the sequence and starts again at the end of the new log. After a failed read the device is reopened from the beginning and every record at or below the last sequence is skipped, so nothing is counted twice. By default the position is kept in memory only, so the first round after a restart starts at the end. With `collectors.kernel_log.position_file` set, the boot identifier and the last sequence are written after a round in which the sequence moved, to a text file of at most 256 bytes (mode `0600`, written to a `.tmp` file next to it, synced and renamed, so a reader sees the old or the new content and never a half-written one). At the first round the file is read back: when it holds the same boot identifier, the device is opened at its beginning and every record at or below the saved sequence is skipped, so events that happened while the agent was down are reported once, and records the kernel dropped from its ring in the meantime are counted in `kernel.log_dropped_total`. A file that is missing, larger than 256 bytes, malformed, from another boot, or written when the boot identifier could not be read is ignored and the collector starts at the end. A file that cannot be written (for example a missing directory) makes the round `degraded` with the reason `faulted` and keeps its samples. The tests cover a restart, a reboot, a corrupt file, a missing directory and a position that does not move. The write happens on the collection thread and was not timed on a loaded disk.

Every round reads at most `max_records_per_round` records (default 4096, at most 65536) and keeps at most `max_events_per_round` events (default 64, at most 1024). Events beyond that still increase their counter and are counted in `kernel.log_events_unreported_total`. A record is at most 8192 bytes, as the kernel limits it; its message is cut at 1024 bytes and a header over 96 bytes is rejected. The reader keeps no record text, only the parsed fields below, and a process name is limited to 32 bytes with control characters replaced.

| Event | What it matches | Fields |
| --- | --- | --- |
| `oom_kill` | `Out of memory: Killed process`, the `Memory cgroup out of memory` form and the `oom_kill_allocating_task` form, plus the `oom-kill:` line that the kernel prints before it | `pid`, `comm`, `scope` (`system` or `memory_cgroup`), `uid`, `anon_rss_kib`, `file_rss_kib`, `shmem_rss_kib`, `total_vm_kib`, and from the context line `constraint`, `oom_cgroup`, `task_cgroup` |
| `block_io_error` | `I/O error, dev`, with the `blk_update_request:` prefix of older kernels, and `Buffer I/O error on dev` | `device`, `status`, `sector`, `operation`, `layer` (`request` or `buffer`) |
| `filesystem_error` | ext4, XFS and btrfs error, read-only remount and shutdown messages | `family`, `device`, `effect` (`error`, `read_only` or `shutdown`) |
| `hardware_error` | `Machine Check`, `Machine check events logged` and `EDAC MC` corrected and uncorrected counts | `source`, `cpu`, `bank`, `controller`, `count`, `corrected` |
| `segfault` | `segfault at`, general protection faults and traps | `pid`, `comm`, `fault`, `error_code`, `cpu`. The faulting addresses are not kept. |
| `lockup` | soft and hard lockups, hung tasks and RCU stalls | `lockup`, `cpu`, `seconds`, `pid`, `comm` |
| `allocation_failure` | `page allocation failure: order:` | `comm`, `order` |

Each event also carries its evidence: `boot_id`, `sequence` and `kernel_micros`, which point at the exact record. The OOM victim is the structured `pid` and `comm` that the kernel prints; no application name is matched against a table. The agent logs each event at `info` with its fields and the collector set hands them over in `CollectionReport.events`; no detector reads them yet, so an event has no incident or rule of its own. Messages from the host that name a command are untrusted text and are never executed.

| Metric | Meaning |
| --- | --- |
| `kernel.log_records_total` | Records read and accepted, from the start of the agent. |
| `kernel.log_dropped_total` | Records that the kernel overwrote before they were read, from the gaps in the sequence. |
| `kernel.log_malformed_total` | Records that could not be parsed and were skipped. |
| `kernel.log_events_unreported_total` | Events over the cap of the round, which are counted below and not kept. |
| `kernel.log_oom_kills_total` | `oom_kill` events. |
| `kernel.log_block_io_errors_total` | `block_io_error` events. |
| `kernel.log_filesystem_errors_total` | `filesystem_error` events. |
| `kernel.log_hardware_errors_total` | `hardware_error` events. |
| `kernel.log_segfaults_total` | `segfault` events. |
| `kernel.log_lockups_total` | `lockup` events. |
| `kernel.log_allocation_failures_total` | `allocation_failure` events. |

All eleven counters are reported every round, including the zeros of a quiet kernel, because the collector read the log and found nothing. They start at zero when the agent starts and are not related to the counters of `/proc/vmstat` such as `oom_kill`, which the default `vmstat` collector reports separately. The cost class is C1: a read per record, bounded by the settings above; it has not been timed on a real kernel.

#### network-depth

Reads `/proc/net/snmp`, `/proc/net/netstat` and `/proc/net/softnet_stat` and reports the counters that tell why packets or connections are lost, which the default `network` and `tcp` collectors do not show. Every counter becomes a rate per second from the second round on; a counter that goes backwards is a reset and gives no value for that round. The definitions are the kernel's, from [`snmp_counter.rst`](https://docs.kernel.org/networking/snmp_counter.html) and `net/core/net-procfs.c`.

| Metric | Source | Meaning |
| --- | --- | --- |
| `net.udp_in_errors_per_second`, `net.udp_rcvbuf_errors_per_second`, `net.udp_sndbuf_errors_per_second` | `Udp: InErrors`, `RcvbufErrors`, `SndbufErrors` | UDP datagrams refused. The buffer errors mean a socket buffer was full. |
| `net.tcp_listen_overflows_per_second`, `net.tcp_listen_drops_per_second` | `TcpExt: ListenOverflows`, `ListenDrops` | A SYN dropped because the accept queue was full, and every SYN dropped while listening, which also includes a failed allocation. |
| `net.tcp_timeouts_per_second` | `TcpExt: TCPTimeouts` | Retransmission timeouts. |
| `net.tcp_backlog_drops_per_second`, `net.tcp_rcvq_drops_per_second` | `TCPBacklogDrop`, `TCPRcvQDrop` | Packets dropped because a socket's backlog or receive queue was full. |
| `net.tcp_abort_on_memory_per_second`, `net.tcp_memory_pressures_per_second` | `TCPAbortOnMemory`, `TCPMemoryPressures` | Connections reset for lack of memory and entries into TCP memory pressure. |
| `net.tcp_syncookies_sent_per_second` | `SyncookiesSent` | SYN cookies sent, which the kernel does when the SYN queue is full. |
| `net.ip_in_no_routes_per_second`, `net.ip_in_csum_errors_per_second` | `IpExt: InNoRoutes`, `InCsumErrors` | Packets with no route and packets with a bad checksum. |
| `net.softnet_processed_per_second`, `net.softnet_dropped_per_second`, `net.softnet_time_squeezed_per_second` | `softnet_stat` columns 1 to 3 | Packets processed in the receive softirq, packets dropped because a CPU's backlog was full, and times the softirq ran out of budget. Summed over the CPUs from the 32 bit counters of each CPU, so a wrap of one counter is not a reset. A change in the number of CPU rows rebases the rate without a value. |
| `net.softnet_backlog_max` | `softnet_stat` column 12 | The longest receive backlog over the CPUs. Kernels that do not print it have the signal `unsupported`. |

A column that the kernel does not print is `unsupported` for that metric alone. A file that cannot be parsed marks the collector `degraded` for the round and the other files are still read. The tests use the formats of the kernel sources and fixtures. The collector also ran once on the development host, idle, through `sysora snapshot`: every file parsed and every rate was zero except the softnet processed rate, so it was **not verified against a live kernel under load**.

#### sockets

Reads `/proc/net/tcp`, `tcp6`, `udp` and `udp6`, which the kernel documents as [deprecated in favor of `tcp_diag`](https://docs.kernel.org/networking/proc_net_tcp.html). `net.tcp_sockets` has one series for each of the twelve TCP states in the `state` label. The queues come from the `tx_queue:rx_queue` column (`net/ipv4/tcp_ipv4.c`): for a listening socket `rx_queue` is the accept queue length, reported as `net.tcp_accept_queue_max`; for the others `tx_queue` is the bytes written and not yet acknowledged and `rx_queue` the bytes received and not yet read. The totals and the largest single value are reported; there is no series for each socket. For UDP, `rx_queue` is the memory allocated for received datagrams. Both address families are added together, and a host without IPv6 is complete with the IPv4 files. A family whose files are all missing is `unsupported` for its metrics. At most 131072 socket lines are read from a file, and a longer file marks the collector `degraded` with the reason `limited`; a line that cannot be read marks it `degraded` with the reason `malformed`. On the development host the established (76) and listening (42) counts were equal to those of `ss`, and the time-wait and UDP counts differed slightly, because the two readings were taken at different moments. The netlink `sock_diag` interface, which gives the accept queue limit and per-socket details, is **not built**: it needs a netlink socket and the tests have no fake for it.

#### sock-diag

Counts the TCP sockets of the kernel through `NETLINK_SOCK_DIAG`, the interface that the kernel recommends over `/proc/net/tcp`. It is an alternative to `sockets` for TCP, with its own metric names (`net.tcp_diag_*`), so that both can run side by side and be compared. It needs no privilege for TCP and no new dependency: the workspace's `rustix` with its `net` feature, and no `unsafe`.

The query. Each round opens a new `AF_NETLINK` socket of protocol `NETLINK_SOCK_DIAG`, sends one fixed 72 byte `SOCK_DIAG_BY_FAMILY` dump request for IPv4 and then one for IPv6 (TCP, every state, no extensions), and reads the answers until the `NLMSG_DONE` message. The socket is non-blocking and each read waits with `poll` against one absolute deadline, `collectors.sock_diag.timeout` (default 1 s), so a kernel that stops answering ends the round as `stuck` with `deadline_exceeded`. Nothing but counters is kept: the memory is the 64 KiB receive buffer plus a fixed tally, whatever the number of sockets. `collectors.sock_diag.max_sockets` (default 262,144) bounds how many records a round examines, dropped ones included. When it is reached the counts cover only part of the tables and the round is `degraded` with `limited`. A datagram larger than the buffer is refused and never cut. An IPv6 family that the kernel does not have is skipped, because it has no sockets to count.

What is counted. `net.tcp_diag_sockets` has one series for each of the eleven states a dump reports (`established`, `syn_sent`, `syn_recv`, `fin_wait1`, `fin_wait2`, `time_wait`, `close`, `close_wait`, `last_ack`, `listen`, `closing`), zero included when the dump finished. A half-open connection of a listener is reported by the kernel as `syn_recv`. For a socket that is not listening `idiag_rqueue` is the bytes received and not yet read, `idiag_wqueue` the bytes sent and not yet acknowledged; they are summed into `net.tcp_diag_recv_queue_bytes` and `net.tcp_diag_send_queue_bytes`, with the largest single value in the two `_max_` metrics. For a listener the same fields are the accept queue length and its limit, so a listener is not added to the byte sums: `net.tcp_diag_listen_queues_full` counts the listeners whose queue length has reached a limit above zero. `net.tcp_diag_retransmitting_sockets` counts the sockets whose retransmission timer is armed with at least one timeout retransmission done (`idiag_retrans` is `icsk_retransmits`); it says nothing about fast retransmits, which `net.tcp_retransmits_per_second` already shows for the whole host. `net.tcp_diag_dropped_total` counts records the collector refused to trust: a payload under 72 bytes, a state outside 1 to 11 and a message type it does not know.

Trust. The messages are read with checked offsets only. A length under 16 or an unfinished message ends the round as `degraded` with `malformed`, and a message the kernel flags `NLM_F_DUMP_INTR` (the table changed during the dump) makes the round `degraded` with `limited`, since a socket may be missing or counted twice. An error number in an `NLMSG_ERROR` or in the `NLMSG_DONE` of a dump decides the state: `EPERM` or `EACCES` is `denied`, a missing family, protocol or request (`ENOENT`, `EINVAL`, `EOPNOTSUPP`) is `unsupported` with `not_present`. A socket that the process may not create (a seccomp filter or `RestrictAddressFamilies=AF_UNIX` in a unit) is `denied` with `permission_denied`. Counts from a failed round are never reported as zero.

What was measured. The tests parse bytes captured from this kernel (7.0.0-44-generic) for loopback sockets: a listener, both ends of a connection with 100 bytes queued, a TIME_WAIT socket, the DONE message, an error for an unknown family and a DONE that carries `ENOENT`. Even without extensions the kernel appends attributes, so those messages are 116 bytes, and a TIME_WAIT message is 88 bytes. They also cover hostile input: bad lengths, stray partial headers, short payloads, impossible states, every prefix and every one-byte mutation of the captured stream, and 3,000 random buffers. On the development host, as an unprivileged user, a real round matched `/proc/net/tcp` and `tcp6` exactly (47 established, 38 listening, 5 in time wait when idle, and 647 established, 39 listening after the test opened 300 loopback connections, with 1,000 unread bytes counted in the receive queue). In a **debug** build the dump took 32 ms cold and 13 ms with those 647 sockets, while reading and parsing the procfs files took 4 ms, so **netlink was not faster on a table this small**; the advantage the kernel documents is for very large tables, which was **not measured** here. The cost class is C2.

Not covered: a kernel without `CONFIG_INET_TCP_DIAG`, a seccomp-restricted unit, a container with its own network namespace and a table above `max_sockets` were run on fakes only. **Verify** them on the real systems.

#### conntrack

Reads `/proc/net/stat/nf_conntrack`, which the `nf_conntrack` module creates. The columns are found by their header names, because their set differs between kernels (`searched` became `clashres`, `delete_list` became `chainlength`). `net.conntrack_entries` is the current number of tracked connections, equal in every CPU row. The rates sum the 32 bit counters of every CPU: `insert_failed`, `drop`, `early_drop` and `invalid`. A non-zero `drop` or `insert_failed` means that the table was full or an insert failed. The fill level against the limit is already reported by the default `limits` collector as `kernel.conntrack_percent`, from `nf_conntrack_count` and `nf_conntrack_max`, so this collector does not repeat it. A host without the module has the collector `unsupported`, which is the case of the development host, where `/proc/net/stat/nf_conntrack` does not exist; the parsing is checked on fixtures of both header layouts only.

Cloud network allowance counters (for example the packets dropped for exceeding a provider's bandwidth or packets-per-second allowance) are read through the `ETHTOOL_GSTATS` ioctl, which needs `unsafe` code that this workspace forbids. They are **not supported** and there is no code for them.

### Event-driven sources

`sysora_collectors::watch` has the machinery for waking a collector before its next scheduled round. It is a library: **the agent does not start it yet**, see the integration point below. An `EventSource` waits for one kernel notification and an `EventHub` runs each source on its own thread, with a bounded channel of triggers (`Trigger` names the source and the collector to run). A full channel drops the trigger and counts it in `EventHub::dropped`, a source is rate limited to one trigger every 250 ms, and a trigger carries no state, so a dropped or coalesced one loses nothing: the collector reads the current state when it runs. Every collector keeps its own polled interval, which reconciles whatever a notification missed. A source that cannot be armed has the state `unsupported`, `denied` or `degraded` in `EventHub::statuses`, with a reason, and starts no thread.

| Source | Mechanism | Wakes | Status |
| --- | --- | --- | --- |
| `pressure-cpu`, `pressure-memory`, `pressure-io` | A PSI trigger written to `/proc/pressure/<resource>` (`some 150000 2000000`) and `poll` for `POLLPRI` | `pressure` | The trigger was accepted by an unprivileged shell on the development host, which refuses windows that are not a multiple of 2 s, so the window is 2 s. The wake-up itself was **not exercised under real pressure**. |
| `mount-table` | `poll` for `POLLPRI` and `POLLERR` on `/proc/self/mountinfo`, after reading it once | `filesystem` | Armed on fakes only, no real mount change was made. |
| `kernel-log` | `poll` for `POLLIN` on `/dev/kmsg` | `kernel-log` | Denied on the development host by `dmesg_restrict`, as for the collector. |
| `cgroup-events` | inotify `IN_MODIFY` on `memory.events`, `pids.events` and `cgroup.events` of the cgroup root | `cgroup` | Works on files of a temporary directory when the host's inotify watch limit allows it; the limit of the development host was exhausted by other processes, so those tests skip there. A host at the limit has the source `degraded`. Only the root cgroup's files are watched. |

| `process-lifecycle` | The process connector: a `NETLINK_CONNECTOR` socket on the group `CN_IDX_PROC` that is sent `PROC_CN_MCAST_LISTEN` (`ProcessLifecycleSource`) | `process` | As an unprivileged user (no root, no capability) on the development host the socket, the bind and the listen request were accepted, the acknowledgement carried error 0, and fork, exec, exit, uid, gid, comm and sid events of the whole host arrived. A test ran `sh -c 'exit 3'`: one process fork, one exec and one exit with a non-zero status were counted and the source woke. In a private network namespace (`unshare -Urn`) the send is refused with `ECONNREFUSED`, which the source reports as `unsupported`. The `permission_denied` path, a kernel built without `CONFIG_PROC_EVENTS`, and the agent under the shipped unit were **not exercised**: **Verify**. |
| `cgroup-lifecycle` | inotify `IN_CREATE` and `IN_DELETE` on the parent directories of the patterns in `collectors.cgroup.paths` (`CgroupLifecycleSource`) | `cgroup` | Parsing and counting were tested on inotify events fed through a socket, and the tree resolution, the cap and the unsupported state on a temporary directory. The tests that need real watches **skip when the host's inotify watch limit is reached, and it was reached on the development host** (65,480 of 65,536 in use by other processes), so no real cgroup or directory creation was observed: **Verify**. |
| `netlink-link` | A `NETLINK_ROUTE` socket bound to `RTMGRP_LINK` | `network` | Receiving these groups is allowed to an unprivileged user on the development host. In a private user and network namespace (`unshare -Urn`), where the test has `CAP_NET_ADMIN`, creating a dummy link woke the source. |
| `netlink-route` | A `NETLINK_ROUTE` socket bound to `RTMGRP_IPV4_ROUTE` and `RTMGRP_IPV6_ROUTE` | `network` | The same test brought the link up with an address and the source woke. |

The lifecycle source watches the parent of each configured cgroup pattern (the pattern without its last component, wildcards expanded once when the source is armed), not the cgroups themselves, so one watch covers all children. The number of watched parents is capped by `max_parents` (at most 64) and the rest is counted as `unwatched_parents`, a parent that cannot be watched because of a permission error or the watch limit is skipped and counted, and none watchable at all makes the source `unsupported` or the matching error. Events are counted for each parent (`created`, `deleted`) in a `LifecycleCounts` handle. Names of the cgroups are **not kept** unless `with_names` is called, and then at most 16 for each parent. A queue overflow, or a watched parent that disappears, also wakes the source and is counted. A parent that appears after the source was armed is not watched until the source is armed again; the polled round of the `cgroup` collector, which lists the tree every time, is the reconciliation. The agent does not start this source or publish its counts yet.

The two netlink sources come from `netlink_sources()` and are **not part of `standard_sources`**, and the agent does not start them. A wake drains at most 64 reads, counts a buffer overflow (`ENOBUFS`) as an event, and never blocks. The polled schedule stays the reconciliation: a lost notification only delays a round to its next scheduled time. A source that cannot open or bind its socket reports `denied` or `unsupported`. The wake-up on the **real host namespace** was not exercised, since changing its links and routes needs root: **Verify**.

The process source reads the kernel's process connector, which reports the events of every process of the host to any subscriber. It keeps only counts in a `ProcessLifecycleCounts` handle: forks and exits of processes (a thread has `pid` different from `tgid` and is not counted), execs, uid and gid changes, other event kinds, malformed messages and queue overflows (`ENOBUFS`, which a busy host can cause). No pid, name, command line or user is kept. It wakes its collector only for an exit with a non-zero wait status of a process, since waking on every fork would be a storm on a busy host and the hub's pacing is the only brake. The acknowledgement of the listen request is read when the source is armed, within 300 ms, so a refusal shows in the status. The wake carries no detail: the `process` collector reads the truth in its next round, and the polled schedule is the reconciliation. The source is not in `standard_sources` and the agent does not start it. The messages are parsed with checked offsets, and the golden vectors are real messages captured from this kernel. A kernel can drop events under load, and the counts are then lower than the truth by that amount, shown only in `overflows`.

The experiment E4 compares waking by a notification with polling. `crates/collectors/tests/event_latency_e4.rs` is the fixture measurement, and it uses a pipe for the wake-up, not a cgroup file: 20 wake-ups at random times gave a median detection of 0.0026 to 0.0036 s and a worst of 0.010 s over several runs, against 0.501 s for polling every second (the median of a model of that polling on the same onsets, plus the measured cost of one round of the 13 default collectors, 0.0005 to 0.0009 s). Six idle watcher threads used 0.015% of a core over 2 s, measured from `/proc/self/task/*/schedstat`, against 0.006% for polling every 10 seconds (one such round every 10 s) plus the 0.05% allowance. The criterion of E4 holds on the fixture: median detection at most the polling median plus 0.1 s, CPU at most the slow polling cost plus 0.05% of a core, and no state lost because the polled interval remains. These numbers come from a fake host on one machine: they say nothing about real events or other hosts.

The integration point is small: the agent loop calls `EventHub::drain` at the start of a round and asks the collector set to run the collectors named by the triggers in that round (in the branch that adds scheduling, `CollectorSet::request` and `Agent::request_collection`), and it logs the statuses at start. That change was not made here.

### The process scan

The process scan is off by default. It is turned on with `collectors.process.scan = true` and is part of the `process` collector, see [`collectors.process`](configuration.md#collectorsprocess). It reads `/proc/<pid>` for the processes that the agent may read and publishes the top consumers per family, plus the facts that the entity graph needs. It reads no command line, no environment and no memory contents.

- **Families and labels.** `process.cpu_cores`, `process.memory_rss_bytes`, `process.memory_pss_bytes`, `process.memory_growth_bytes_per_second`, `process.io_read_bytes_per_second`, `process.io_write_bytes_per_second`, `process.open_files` and `process.threads` carry the labels `pid`, `start` and `name`. `start` is the start time of the process in clock ticks since boot from `/proc/<pid>/stat`, so a reused pid is a different series. `name` is the `comm` field limited to 32 characters of `[A-Za-z0-9._:+-]`, and anything else is replaced. Each family publishes at most `collectors.process.top_k` series per pass, so the process series are bounded by `8 * top_k + 4`, which is 68 with the default.
- **Ranking.** A family ranks the processes whose value was read in this pass. A process that was in the top of the family in the previous pass keeps its place unless another one is more than 25% larger. Memory is ranked by RSS. PSS is read from `smaps_rollup` for the `pss` largest processes by RSS only, so it refines the values of processes that RSS already ranks high and never promotes a small process. Everything outside the top is not published. There is no `other` aggregate, because with rotating reads a sum of the rest would be a number that nobody measured.
- **Rates.** `process.cpu_cores` is the CPU time (`utime` plus `stime`) between two reads of the same process, divided by the time between the reads. `process.io_*` come from the storage bytes (`read_bytes`, `write_bytes`) in `/proc/<pid>/io` and are rates between two reads. CPU and I/O series have no value for a process until it has been read twice, and a value of zero is not published, so the top of a family never fills up with idle processes. `process.memory_growth_bytes_per_second` is an exponentially smoothed rate of change of the RSS with the time constant `growth_window`, and only positive growth is published. A counter that goes backwards gives no value for that read.
- **Tiers.** Tier 0 reads `stat` of as many processes as `max_reads` and `time_budget` allow, in rotation. A process that is already in a top is read at every pass, new processes get half of the tier-0 reads, and the rest rotate over the known processes. Tier 1 reads `io` and counts `fd` for up to `detail` leaders by CPU, RSS and threads, plus the current members of the I/O and descriptor tops. Tier 2 reads `smaps_rollup` for `pss` processes. A read of `smaps_rollup` that takes more than 10 ms takes that process out of tier 2 for 32 passes, because the kernel walks the page tables of the process for it.
- **Coverage.** `process.count` is the number of entries listed in `/proc` and is published only when the listing was complete. `process.scan_coverage_percent` is the share of the listed processes whose `stat` was read in the pass, `process.scan_duration_seconds` is the wall time of the pass and `process.scan_reads` is the number of file operations that it used. Between passes the collector publishes nothing from the scan, because `collectors.process.every` rounds pass between two scans.
- **Missing data.** A tier that the kernel refuses for every candidate marks the series it feeds as `denied` in the capability registry, one that it refuses for some candidates marks them `degraded`, both with the reason `permission_denied` and the counts. A non-root agent can read `stat` of every process but not `io`, `fd` or `smaps_rollup` of processes of other users, so on such a host the I/O, descriptor and PSS series cover only its own user's processes and say so. A tier cut by `max_reads` or `time_budget` marks its series `degraded` with the reason `limited`. A listing cut by `max_listed`, a pass that examined fewer processes than were listed, a `max_tracked` that was reached and a descriptor count that stopped at 262,144 mark the collector `degraded` with the reason `limited`. A pass that has not finished its listing before the time budget ended publishes nothing and says so.
- **Identity.** Each pass hands the entity graph the processes it read, with pid, start time, parent, state and cgroup path, together with how complete the read was, see [Entity graph](architecture.md#entity-graph). The scan does not name services or applications. A unit or a container is derived only from the shape of the cgroup path.
- **Cost.** The bounds above are tested with a fixture of 100,000 processes. On one development machine with about 440 processes, under a load average of about 5 and as a normal user, a pass with the default settings used about 50 ms of CPU, which is the default `time_budget`, and a pass that read only `stat` used about 15 ms. Reading `smaps_rollup` of one browser-sized process took about 12 ms. These numbers describe that one machine and one kernel. They are not a benchmark, and the scan stays off until you turn it on.

The cgroup collector adds a few series when `collectors.cgroup.discovery` is enabled or when `io.stat`, `memory.events` and `pids.events` exist: `cgroup.io_read_bytes_per_second` and `cgroup.io_write_bytes_per_second` per `device` (`major:minor`, at most 16 devices per cgroup, and a longer `io.stat` marks the collector `degraded` with the reason `limited`), the counters `cgroup.memory_high_events_total` and `cgroup.pids_limit_hits_total`, and `cgroup.pressure_some_stall_percent` and `cgroup.pressure_full_stall_percent`, which are computed from the growth of `total` in the cgroup's pressure files like the host's `pressure.*_stall_percent`.

Pressure per cgroup. For each listed or discovered cgroup the collector reads `cpu.pressure`, `memory.pressure` and `io.pressure`, each with a `some` and a `full` line. It reports the kernel's 10 second average as `cgroup.pressure_some_avg10` and `cgroup.pressure_full_avg10`, and the share of the interval in which tasks of the cgroup were stalled as `cgroup.pressure_some_stall_percent` and `cgroup.pressure_full_stall_percent`, all with the label `resource` (`cpu`, `memory` or `io`). The stall share is the growth of the `total` counter, in microseconds, over the monotonic time between two rounds, so it appears from the second round, a `total` that goes backwards is an interruption of the series, and a value above 100 that comes from the timing of the two reads is capped. A cgroup directory that has no pressure files is `unsupported` with the reason `not_present` for `cgroup.pressure_some_avg10` of that `resource`, and the detail says why the file can be missing: a kernel without pressure stall information for cgroups, `cgroup_disable=pressure` or `psi=0`, or a `cgroup.pressure` of 0 in that cgroup. A cgroup that does not exist is not reported this way. A file without a `full` line makes the `full` series of that resource `unsupported`; no kernel that prints such a file was available here, and the case is tested with a fake file. A file that the user may not read is `denied`. The round is not `degraded` by any of these.

What was measured. On the development host (kernel 7.0.0-44-generic, cgroup v2) the root cgroup and a user slice have the three files with both lines each, and there is no `irq.pressure`. In a throwaway cgroup created and removed by an unprivileged user under its own delegated systemd tree, writing `0` to `cgroup.pressure` made the three files disappear (`No such file or directory`), and writing `1` brought them back with `total=0`, which the collector reads as a counter reset and an interruption. The tests use the text of the real files of that slice as golden input, check the stall shares over a 10 second step, and cover a cgroup without the files, a file without a `full` line, a denied file, and a cgroup that switches pressure off and on. The cgroup collector was not run against a kernel that has no pressure stall information at all, since the development host has it: **Verify** on such a kernel.

### Capabilities

Every collector, and every signal inside one, has a capability state: `available`, `degraded`, `unsupported`, `denied`, `disabled` or `stuck`. Each state has a reason code, a detail and the time since it holds. A collector that the configuration leaves out is declared `disabled`. The agent logs a change once, at a level that matches its severity, and `sysora status` lists everything that is not available. The status file carries the whole registry. A file that gates one series and that the kernel refuses is reported as a `denied` signal naming the series and the path, and the other series of the collector are still reported; a missing file is silent, because many kernels do not have it. The design is in [ADR 0011](adr/0011-explicit-data-quality-and-capability-registry.md).

### Agent vitals

The agent publishes numbers about itself as series, so the same rules that watch the host can watch the agent. The values describe the state at the end of the previous round, and they join the samples of the next one. `agent.tick_duration_seconds` and `agent.collector_errors` start with the second round.

| Metric | Kind | Unit | Meaning |
| --- | --- | --- | --- |
| `agent.tick_duration_seconds` | gauge | `seconds` | How long the previous round took. |
| `agent.collector_errors` | gauge | `count` | Collectors that failed in the previous round. A collector that is unavailable is not counted. |
| `agent.series` | gauge | `count` | Series held in the store. |
| `agent.samples_rejected_total` | counter | `count` | Samples the store refused: over the series limit, not finite, or out of order. |
| `agent.sink_errors_total` | counter | `count` | Failed deliveries to sinks. |
| `agent.observer_faults_total` | counter | `count` | Observer panics and soft faults. |
| `agent.observers_disabled` | gauge | `count` | Observers disabled after repeated faults. |
| `agent.open_incidents` | gauge | `count` | Incidents that are open. |
| `agent.models_loaded` | gauge | `count` | Models loaded from the model pack. |
| `agent.models_rejected` | gauge | `count` | Models the loader rejected. |

The process collector adds `agent.memory_rss_bytes`, `agent.cpu_percent`, `agent.open_files` and `agent.threads`, which are in the table above.

#### Governor and budgets

The governor reads the agent's own CPU, resident memory, round duration and queue depth, and moves the agent between four levels, see [Resource budgets](budgets.md#the-governor). Its state is published as series, so the rules that watch the host can watch the budgets too.

| Metric | Kind | Unit | Meaning |
| --- | --- | --- | --- |
| `agent.governor_level` | gauge | `count` | The level at the end of the previous round: 0 normal, 1 conserve, 2 minimal, 3 safe. |
| `agent.governor_transitions_total` | counter | `count` | Level changes since the agent started. Every change is also a finding, see [Level changes](budgets.md#level-changes). |
| `agent.budget_ratio` | gauge | `ratio` | Use over budget in the last completed window, with the label `resource`: `cpu`, `memory`, `round` or `queue`. 1.0 is the budget. It is absent until the first window ends, and `cpu` and `memory` are absent while the agent cannot read its own `/proc/self` files. A missing value is never reported as 0. |
| `agent.sources_paused` | gauge | `count` | Sources the governor has paused. |

#### Stages and sinks

A round has five stages: `collect` (the collectors), `store` (ingest and eviction), `evaluate` (the observers and the incident tracker), `deliver` (handing records to the sinks) and `status` (writing the status file). The agent measures each one with the thread CPU clock, and the sink threads with their own.

| Metric | Kind | Unit | Meaning |
| --- | --- | --- | --- |
| `agent.stage_duration_seconds` | gauge | `seconds` | Wall time of a stage in the previous round, with the label `stage`. A stage that has not run yet has no value. |
| `agent.component_cpu_percent` | gauge | `percent` | Exponential average of the thread CPU time of a stage as a share of one core, with the label `component` (the stage names above). The weight of the newest round is 0.2. The `deliver` value includes the CPU of the sink threads. It is absent where the platform has no thread CPU clock. |
| `agent.sink_queue_depth` | gauge | `count` | Records that wait for a sink or are being delivered, with the label `sink`. The label is the sink name, and a second sink of the same name is `name#2`. |
| `agent.sink_dropped_total` | counter | `count` | Records a sink queue dropped because it was full or already closed, with the label `sink`. |
| `agent.sink_latency_seconds` | gauge | `seconds` | How long the sink took for its last batch, with the label `sink`. It is absent until the first delivery. |

#### Models and caps

| Metric | Kind | Unit | Meaning |
| --- | --- | --- | --- |
| `agent.model_inferences_total` | counter | `count` | Inferences of a model that produced a score, with the label `model`. |
| `agent.model_latency_seconds` | gauge | `seconds` | How long the model observer took in the last round in which it ran an inference, with the label `model`. It covers reading the window and the inference. A round without an inference gives no value. |
| `agent.caps_hit_total` | counter | `count` | Items that a cap refused or left out, counted in every round, with the label `cap`: `store.max_series`, `flow.sink_queue_records`, `collectors.filesystem.max_mounts`, `collectors.cgroup.max_cgroups`, `collectors.disk.max_devices`, `collectors.network.max_interfaces`, `store.owner_quota` when a quota is set and `store.tiers.max_series` when tiers are on. The status file lists each cap with its limit. |

#### History tiers and baselines

| Metric | Kind | Unit | Meaning |
| --- | --- | --- | --- |
| `agent.tier_series` | gauge | `count` | Series that have tier buckets. Absent when `store.tiers.enabled` is false. |
| `agent.tier_bytes` | gauge | `bytes` | Bytes held by the tier buckets that exist now, at 32 bytes a bucket. The most it can reach is in the status file as `tiers_declared_bytes`. |
| `agent.baseline_saves_total` | counter | `count` | Times the baselines were written to disk. Absent when `store.baselines.enabled` is false. |

The `history` section of the status file also has the state of the baseline file: `disabled`, `missing`, `loaded` with its series, buckets and time, or `ignored` with the reason, and the last error of a save.

#### Configuration reloads

| Metric | Kind | Unit | Meaning |
| --- | --- | --- | --- |
| `agent.reloads_total` | counter | `count` | Reload attempts since the agent started, applied, unchanged or rejected. |
| `agent.reload_failures_total` | counter | `count` | Reload attempts that were rejected, so the agent kept running on the previous configuration. The reason is in the finding `agent.reload_failed` and in the `reload` section of the status file. |

A reload leaves these counters and the counters of observers and sinks that were replaced going forward: the totals of retired observers and sinks are carried over, so a counter never goes back after a reload. See [Reloading the configuration](configuration.md#reloading-the-configuration).

### Model scores

A loaded model publishes one series, `model.score`, with the label `model=<id>`. It is a gauge with the unit `ratio`, between 0 and 1. It is not produced by a collector: the model observer adds it after the detectors have run, so rules see it in the next round. See [The `model.score` series](observers.md#the-modelscore-series). With `models.calibration = "host"` the observer also learns what the score of each output looks like on this host, holds its findings back while it does, and the status shows the learned quantile next to the pack threshold, see [Calibrating a model per host](observers.md#calibrating-a-model-per-host).

## Limits of what can be seen

- There is **no total visibility** into business rules without instrumentation or integration.
- eBPF does not replace semantic traces, must not indiscriminately capture payloads, and has kernel and permission requirements.
- The agent must **detect capabilities at init** and fall back to procfs/journald when eBPF is unavailable.
- Secrets, request bodies and sensitive content are **not collected by default**.
- Every event identifies PID, cgroup, host, service, deployment and timestamp. The pipeline must cope with **PID reuse** and **divergent clocks**.

In v0.1 the agent sees only what the kernel exports through procfs, sysfs and cgroup v2, and only for the namespaces it runs in. [What a container cannot see](deployment.md#what-a-container-cannot-see) lists what changes in a container. A sample carries a metric name, labels and a timestamp. It carries no PID or deployment, so PID reuse does not arise yet. The store rejects a sample that is up to one second older than the newest point of its series, and counts it in `agent.samples_rejected_total`. A larger step back is taken as a change of the clock: the sample is accepted, the series records an interruption with the reason `clock_step`, and the windows that observers read start at that sample. A clock that moves backwards does not make the agent unhealthy.

## Event Intelligence Engine

Rust pipeline:

```mermaid
flowchart LR
  A["Async collection"] --> B["Normalization"]
  B --> C["Redaction"]
  C --> D["Window aggregation"]
  D --> E["Log fingerprints<br/>and dedup"]
  E --> F["Features"]
  F --> G["Anomaly detection"]
  G --> H["Local correlation"]
  H --> I["Evidence package"]
```

- **Techniques:** approximate histograms/quantiles, rates, derivatives, EWMA, MAD, change-point detection and compact models.
- **History:** a bounded circular buffer (for example 15 minutes) plus references to evidence.
- **Priority:** important events get priority; data loss is counted.

What exists in v0.1:

| Stage | In v0.1 |
|---|---|
| Async collection | Implemented as synchronous rounds. The collectors run one after another. |
| Normalization | Implemented. Every collector returns samples with a metric name, a unit, labels and a timestamp. |
| Redaction | Not implemented. The agent reads numbers from procfs, sysfs and cgroups, not logs or payloads. |
| Window aggregation | Implemented in `sysora-event-engine`: a bounded series per metric and label set, with mean, standard deviation, median, MAD, minimum, maximum and a least-squares trend over a window. |
| Log fingerprints and dedup | Not implemented. There is no log source. |
| Features | Implemented for models only. A model reads windows of named series as its inputs. |
| Anomaly detection | Implemented in `sysora-observers`: threshold, forecast, anomaly and shift detectors, and models, all as [observers](observers.md). |
| Local correlation | Partly. Findings in the same domain join one incident. There is no correlation across domains. |
| Evidence package | Partly. A finding carries numeric evidence, such as the value and the limit it crossed. Logs, traces and diffs are not attached. |

| Technique | In v0.1 |
|---|---|
| Rates and per-round deltas | Implemented: the `*_per_second` metrics, and the `delta` signal of threshold rules. |
| Median and MAD, change-point detection | Implemented: the anomaly detector uses the median and the MAD, and the shift detector is a CUSUM. |
| Trend | Implemented: the forecast detector fits a least-squares line and estimates when a limit is reached. |
| Compact models | Implemented as a loader and an observer. The `sysora-trained` pack ships three Nano models, with Lab evidence only. |
| Approximate histograms and quantiles, EWMA | Implemented as two primitives in `sysora-event-engine` ([`stats`](../crates/event-engine/README.md#statistics)): `Ewma`, an average with a half-life that weighs the past by elapsed time, and `QuantileSketch`, a log-bucketed sketch with a fixed relative error (1% by default) and a hard bound on its buckets that merges exactly. Threshold rules use the first as `signal = "ewma"` and compute `signal = "quantile"` exactly over the window ([configuration](configuration.md#threshold-rules)); the sketch backs the [per-host calibration of model scores](observers.md#calibrating-a-model-per-host). Histograms of metric values are not built. |

History is a ring buffer per series, 360 points by default. At the default interval that is one hour (`store.capacity_per_series`). References to evidence and event priority are Conceptual. Loss is counted in `agent.samples_rejected_total` and `agent.sink_errors_total`.

## Adaptive observability

Collection intensity follows the host's state:

| State | Behavior |
|---|---|
| `NORMAL` | Low sampling; metrics every 10 s as a starting point |
| `SUSPECT` | Increase targeted collection |
| `INVESTIGATE` | Specific traces/diagnostics under a budget |
| `CRITICAL` | Engage the Hub and LLM |
| `RECOVERY` | Verify, then reduce collection with hysteresis |

Conceptual, planned for [M1](roadmap.md#m1-governor-schedules-and-bounded-flow), where the states become the levels of the [governor](budgets.md#the-governor). The v0.1 agent has no states. It collects every `agent.interval`, and the interval does not change while it runs.

The states and their meaning come from the specification. The transitions below are **illustrative** and must be defined and tested during M1.

```mermaid
stateDiagram-v2
  [*] --> NORMAL
  NORMAL --> SUSPECT: weak anomaly signal
  SUSPECT --> NORMAL: signal clears
  SUSPECT --> INVESTIGATE: anomaly confirmed
  INVESTIGATE --> CRITICAL: incident declared
  INVESTIGATE --> RECOVERY: signal gone
  CRITICAL --> RECOVERY: action verified or incident closed
  RECOVERY --> NORMAL: stable for the hysteresis period
  RECOVERY --> SUSPECT: signal returns
```

Rules that always apply:

- Hard cost ceilings exist in **every** state.
- Never instrument more if doing so would worsen host pressure.

## Worked volume example (hypothetical)

- 20 hosts × 100 events/s = **172.8 million events/day**.
- At 200 bytes/event ≈ **34.56 GB/day** before aggregation.
- Two incidents per host per day ⇒ 40 investigations before deduplication, each possibly with several calls.

Conclusion: an LLM must never process this volume continuously. It sees incidents, not the stream.

## Performance and isolation

- Tokio, bounded channels, ring buffers and batching.
- Internal backpressure that **never propagates blocking to applications**.
- Adaptive sampling, priorities, TTLs, deduplication, circuit breakers and jitter.
- Bounded disk spool.
- cgroups / systemd `CPUQuota` / `MemoryMax` and a thread limit for the agent.
- Do not trace every syscall continuously; keep aggregations in the kernel where appropriate.
- Bound label cardinality.
- Watchdog, graceful shutdown and a health check for the agent itself.

What exists in v0.1:

| Design intent | In v0.1 |
|---|---|
| Tokio, bounded channels, ring buffers and batching | Ring buffers are implemented, one per series, bounded by `store.capacity_per_series` and `store.max_series`. The agent is synchronous. It has no async runtime and no channel between stages. Besides the main thread, a thread named `sysora-signals` waits for SIGINT and SIGTERM, a build with the `uplink` feature and `[hub] enabled` adds one thread named `sysora-uplink` (see [the Hub](hub.md)), and a round starts short-lived threads for two collectors, see the paragraph below the table. Records go to the sinks once per round. Tokio, channels and batching are Conceptual. |
| Backpressure that never blocks applications | No application talks to the agent, so nothing can block one. Sinks are written inside the round, so a sink that never returns stalls the round. Hangs are not isolated. The status file stops updating, and `sysora health` fails. |
| Adaptive sampling, priorities, TTLs, deduplication, circuit breakers and jitter | Partly. A failing collector backs off, which acts as a circuit breaker. A series that stops reporting expires after `store.stale_after`. Hysteresis and one incident per domain reduce repeats. The schedule has no jitter. Adaptive sampling and priorities are Conceptual. |
| Bounded disk spool | Not implemented. The file sink is bounded to `keep` + 1 files of at most `max_bytes` each. It is a log, not a spool for delayed delivery. |
| cgroups, `CPUQuota`, `MemoryMax` and a thread limit | The systemd unit sets `MemoryMax=256M` and `TasksMax=64`, and no `CPUQuota`. The DaemonSet sets a CPU request and a memory limit. See [Resource sizing](deployment.md#resource-sizing). |
| No continuous syscall tracing | Not applicable until eBPF exists. |
| Bound label cardinality | Implemented. The store holds at most `store.max_series` series, and each collector caps the mounts, devices, interfaces or cgroups it measures. |
| Watchdog, graceful shutdown and a health check | Graceful shutdown and the health check are implemented. SIGINT and SIGTERM flush the sinks and write a final status, and `sysora health` reads the status file. The status file also names the process of the agent in `pid`, and `sysora stop` uses it to find the agent, see [`agent stop` and `stop`](cli.md#agent-stop-and-stop). There is no watchdog. |

**Threads.** The agent has its main thread, `sysora-signals` and one `sysora-sink-<n>` worker for each sink. An agent that `sysora agent start` launched also has `sysora-log-rotation`, which looks at the size of the log once a minute, see [the log](cli.md#the-log). Two collectors do reads that can block, each on a thread of its own, so that a blocked read cannot stop a round. The filesystem collector keeps a pool of `sysora-statvfs` threads between rounds. It takes an idle thread for each mount it probes, starts a new thread only when none is idle, starts all the probes of a batch before it reads any result, and keeps at most `collectors.filesystem.max_mounts` threads idle. A thread whose `statvfs` has not returned by `probe_deadline` stays with its mount, which is reported as stuck and is not probed again until the call returns. With the 8 mounts of the development machine the agent has 10 threads from its first round and starts no other thread afterwards. When `collectors.cgroup.names` is enabled, the cgroup collector starts `sysora-container-names` for the request to the container runtime, at most once per `retry` while a container has no name and never more than one at a time, see [`collectors.cgroup.names`](configuration.md#collectorscgroupnames). Verify: the systemd unit sets `TasksMax=64`, which is also the default of `max_mounts`, so a host with many mounts may be unable to start every probe thread. The mount would then be skipped and the filesystem collector reported degraded. This comes from reading the code and has not been tested on such a host. A build with the `uplink` feature and `[hub] enabled = true` has one more thread, `sysora-uplink`, which owns the connection to the Hub and the spool. The producers of the status snapshot and of case files run inside the round, only enqueue a record and start no thread of their own.

## Initial targets (to validate, not guarantees)

- Agent without optional host-side models ≤ 100 MB RSS.
- Host-side models: up to a further 100 MB of resident memory combined (a ceiling, not a target; see [ADR 0004](adr/0004-host-model-memory-budget.md)). Worst case is therefore about 200 MB, roughly 5% of a 4 GB host.
- ≤ 1% of one core on average under normal load.
- Application p95 increase < 1%.
- Metrics every 10 s; 15-minute ring buffer within a memory budget.
- 20 hosts sharing one Hub.

Validation plan: benchmark on a 4 GB host running a PHP workload, with and without the agent; test saturation, disconnection, full queues, event loss, concurrency and incident storms. Limits should be adapted to the hardware.

These are targets. They stay targets until they are measured and the results are published here. Two bounds in v0.1 come from the code and not from a measurement. The series store holds at most 360 points of 16 bytes for each of 4096 series by default, which is 22.5 MiB, and the models are loaded inside `models.memory_budget_mb`. The default ring buffer is longer than the 15-minute target: one hour at the default interval. Hub-related targets are Conceptual, because there is no Hub.

### First measurement

A first measurement exists. It is a smoke test of the footprint, not the validation plan above. It ran on the development machine (Linux, 19 GiB of RAM) with a release build, the 13 collectors, no model pack and no workload. After the first round the agent sampled about 130 series per round. Each run started the agent, waited two seconds, and then read the CPU time and the resident memory of the process from `/proc` for the duration of the run.

| Interval | Run | CPU, share of one core | Resident memory | Threads |
| --- | --- | --- | --- | --- |
| 1 s | 40 s | 0.25% | 5.2 MiB | 2 |
| 10 s, the default | 60 s | 0.02% | 4.9 MiB | 2 |

The agent exited with status 0 on SIGTERM. The two threads are the main thread and `sysora-signals`. The short-lived threads that some collectors start inside a round, listed under [Performance and isolation](#performance-and-isolation), are not in that number. `scripts/footprint.sh`, or `make footprint`, repeats the measurement with any binary, interval and duration. Over a short run at the default interval the CPU share is below the resolution of the clock ticks that `/proc` reports, so use a run of a minute or more.

The measurement did not record the commit it ran on, and it found a release binary of 3.0 MB. The release build at commit 8bc0352 is 3.5 MB (3,520,128 bytes): an x86_64 executable linked dynamically against glibc and stripped, built with the release profile of the workspace `Cargo.toml` (`lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`). The [overhead measurement](#overhead-against-v01) repeats the CPU and memory figures on a later build. The release workflow builds musl binaries, and their size was not measured.

What this does not show: a long run in which the ring buffers fill, a host with thousands of series or hundreds of containers, a loaded model pack, incidents in progress, a 4 GB host, and the effect on a workload. The targets for those stay unmeasured.

### Overhead against v0.1

The M0 target is at most 0.5 MiB more resident memory and 0.05% of a core more than v0.1. To check it, `scripts/footprint.sh` measured a release build of the v0.1 code (commit `dbd0b58`, 3,006,696 bytes) and a release build of the code of commit `f0e8d50` (3,533,744 bytes, with the version string still `0.1.0-dev`), on the development machine and with the models and the status file off. The two agents ran at the same time, and the one that started first alternated from one pair to the next, so the other work on the machine falls on both. The machine was in use, with a load average of about 3.

| Interval | Run | v0.1, CPU | Now, CPU | v0.1, resident | Now, resident |
| --- | --- | --- | --- | --- | --- |
| 1 s | 120 s | 0.33% | 0.53% | 5.3 MiB | 6.1 MiB |
| 1 s | 120 s | 0.25% | 0.40% | 5.3 MiB | 6.1 MiB |
| 1 s | 120 s | 0.21% | 0.29% | 5.3 MiB | 6.1 MiB |
| 10 s | 300 s | 0.01% | 0.02% | 5.1 MiB | 5.8 MiB |
| 10 s | 300 s | 0.01% | 0.02% | 5.0 MiB | 5.8 MiB |

**The memory target is not met.** Resident memory is 0.7 MiB to 0.8 MiB higher at both intervals. **The CPU target is met at the 10 s default and not at one second.** The difference is 0.01 points at 10 s, which is a few clock ticks of 10 ms over 300 s and therefore coarse, and 0.08 to 0.20 points at one second.

What the two builds show about the cause is partial:

- **Memory.** One sample of each agent, 15 s after the start at a one second interval, split by `/proc/<pid>/status`: file-backed pages went from 4,644 kB to 5,212 kB and anonymous pages from 512 kB to 736 kB. Of the 792 kB more, 568 kB is file-backed, which is about the size of the growth of the binary, 527 KB.
- **CPU.** A count of system calls over 12 rounds at one second, made with `strace -c -f`, shows 97 `clone3` calls in the current agent and none in v0.1. The filesystem collector starts one thread for each mount in every round, 8 on this machine, to probe it under a deadline, and each thread takes about a dozen system calls to start and to end (`mmap`, `mprotect`, `sigaltstack`, `rt_sigprocmask`, `set_robust_list`, `munmap`, `madvise` and others). The time that `strace` attributes to those extra calls adds up to a few milliseconds a second, which is the order of the difference at one second. This was the likely cause. A pool of probe threads that live across rounds was built afterwards, and [the probe pool](#the-probe-pool) shows that it removed the difference at one second.

What this does not show: other machines and kernels, a loaded model pack, a host with many mounts, where the number of probe threads started in every round grew up to `collectors.filesystem.max_mounts`, and a 2 GB or 4 GB host. Five pairs give no interval for the difference.

### The probe pool

The filesystem collector now keeps its `statvfs` threads between rounds, see [Performance and isolation](#performance-and-isolation). Two comparisons were made on the development machine, with the method of the section above: the agent before the change against the agent after it, and v0.1 against the agent after it. The agent before the change is `main` at commit `a34c0fc` (4,313,400 bytes), the agent after it is commit `708af26` (4,479,288 bytes, which also holds the `completions` command), and v0.1 is commit `dbd0b58` (3,006,696 bytes). The models and the status file were off, the machine had 8 mounts and was in use, and the two agents of a pair ran at the same time.

Before and after the change:

| Interval | Run | Before, CPU | After, CPU | Before, resident | After, resident | Threads |
| --- | --- | --- | --- | --- | --- | --- |
| 1 s | 120 s | 0.53% | 0.38% | 6.4 MiB | 6.4 MiB | 2, then 10 |
| 1 s | 120 s | 0.56% | 0.38% | 6.3 MiB | 6.4 MiB | 2, then 10 |
| 1 s | 120 s | 0.57% | 0.35% | 6.4 MiB | 6.4 MiB | 2, then 10 |
| 10 s | 300 s | 0.06% | 0.03% | 6.3 MiB | 6.1 MiB | 2, then 10 |
| 10 s | 300 s | 0.05% | 0.04% | 6.1 MiB | 6.3 MiB | 2, then 10 |

v0.1 and after the change:

| Interval | Run | v0.1, CPU | After, CPU | v0.1, resident | After, resident |
| --- | --- | --- | --- | --- | --- |
| 1 s | 120 s | 0.32% | 0.35% | 5.1 MiB | 6.0 MiB |
| 1 s | 120 s | 0.30% | 0.35% | 5.1 MiB | 6.4 MiB |
| 1 s | 120 s | 0.31% | 0.35% | 5.1 MiB | 6.3 MiB |
| 10 s | 300 s | 0.03% | 0.03% | 4.9 MiB | 6.2 MiB |
| 10 s | 300 s | 0.03% | 0.04% | 4.9 MiB | 6.2 MiB |

- **CPU.** At one second the change cut 0.15 to 0.22 points of a core in the three pairs, and the agent after it uses 0.03 to 0.05 points more than v0.1. At the 10 s default the difference from v0.1 is 0.00 to 0.01 points. The M0 target of 0.05 points is met in all five pairs, and in one of them at the limit, because the figures have a resolution of 0.01 points. This supports the earlier reading that starting a thread for each mount in every round was the cause. `strace -c -f` over about 12 rounds at one second counted 9 `clone3` calls, the 8 probe threads and `sysora-signals`, in place of 97.
- **Memory.** The change did not move it: the two agents differ by at most 0.2 MiB, in both directions. Against v0.1 the agent uses 0.9 MiB to 1.3 MiB more, so **the memory target is still not met**. The gap is larger than the 0.7 MiB to 0.8 MiB of the earlier measurement, and the binary is 0.9 MB larger than it was then, but the growth was not split by kind for this build, so its cause is not known.
- **The collector alone.** A throwaway benchmark test that is not in the repository ran the collector over 8 simulated mounts for 20,000 rounds in a release build. A round took 207 to 212 microseconds of wall time and 510 to 526 microseconds of CPU before the change, and 47 microseconds and about 101 microseconds after it.

What this does not show: other machines and kernels, a loaded model pack, a host with many mounts, where the pool holds up to `collectors.filesystem.max_mounts` threads for as long as the agent runs, and a 2 GB or 4 GB host. Five pairs give no interval for the differences.

### Cross-checking the values

`scripts/cross-check.sh BINARY`, or `make cross-check`, takes a snapshot of three seconds and compares what it sees with other tools on the same host: `free` for memory and swap, `df` for every filesystem it can read, `/proc/loadavg` and `/proc/uptime`, `vmstat` for CPU, `ss` for established connections and `iostat` for the block devices. To give the disk collector something to measure, it writes with direct I/O to the temporary directory while it runs, at most 819 MB (200,000 blocks of 4 KiB) and for at most four seconds. It needs `free`, `df`, `vmstat`, `jq`, `awk` and `ss`, and exits 2 with a message that names the first one it does not find. `iostat` is optional: without it the check of the block devices is skipped, and the output says so. It exits 1 if any value is outside its tolerance, and it says which one.

The tolerances are not zero, because the tools read the kernel at slightly different instants: nothing for totals, a percentage point for memory, half a point for filesystem fill, 15 points for CPU and for busy time, and 30% for disk rates. On the development machine (kernel 7.0, one NVMe device, one SATA device, a swap device and zram) four consecutive runs gave 39 checks and no difference. With a sustained write of about 115 MB/s, `iostat` and the agent gave 27,915 and 27,916 write operations a second, and 44.80% busy against 44.80%.

That shows the formulas agree with the standard tools on one kernel and one set of devices. It does not show it for other distributions and kernels, other filesystems or cgroup layouts, and the golden files that the roadmap asks for from at least six combinations do not exist yet.
