# sysora-collectors

Collectors read Linux kernel interfaces and turn them into `sysora_telemetry::Sample`s.

They need no root, no network, no external commands and no eBPF: only files under `/proc`, `/sys` and the cgroup v2 tree, plus a `statvfs` call on each mount point that the `filesystem` collector measures. The one optional exception is the container name lookup of the `cgroup` collector, which is off by default and reads from a container runtime's Unix socket, see [Container names](#container-names). The agent opens no socket for `statvfs`, but `nfs`, `nfs4` and `cifs` are in the default `include_fstypes`, so the call can reach a network filesystem, and the kernel may then contact the file server to answer it. **Verify** on a host that has such a mount. Every path goes through `sysora_host::HostPaths`, so the same code observes a bare-metal host, a virtual machine, a container, or a whole Kubernetes node from a `DaemonSet`, and the tests run against fake directory trees.

```rust
use sysora_collectors::{CollectorKind, CollectorsSettings};
use sysora_host::HostPaths;
use sysora_telemetry::Timestamp;

let mut collectors = CollectorsSettings::default().build();
assert_eq!(collectors.len(), CollectorKind::ALL.len());

let paths = HostPaths::system();
let report = collectors.collect(&paths, Timestamp::now());

assert!(report.samples.iter().all(|sample| sample.value.is_finite()));
assert_eq!(collectors.status().len(), collectors.len());
```

## Collectors

| Name | Source | What it reports |
| --- | --- | --- |
| `memory` | `/proc/meminfo` | total, available and used memory, swap use |
| `vmstat` | `/proc/vmstat` | OOM kills, major faults, swap paging and reclaim stalls per second |
| `pressure` | `/proc/pressure/*` | PSI `some` and `full` averages for cpu, memory and io |
| `load` | `/proc/loadavg` | load averages and load per online core |
| `uptime` | `/proc/uptime` | seconds since boot, so reboots are visible |
| `cpu` | `/proc/stat` | usage, user, system, iowait and steal shares, context switches, runnable and blocked tasks |
| `filesystem` | mount table and `statvfs` | size, free space, used and inode percentages, read-only state per mount |
| `disk` | `/proc/diskstats` | throughput, operations, busy time, queue depth and latency per disk |
| `network` | `/proc/net/dev` | throughput, packets, errors, drops and link state per interface |
| `tcp` | `/proc/net/snmp`, `/proc/net/netstat` | established connections, retransmits, resets and errors, and the share of data segments that were retransmitted |
| `limits` | `/proc/sys` | file handle, connection tracking and task table fill levels |
| `cgroup` | cgroup v2 files | memory working set against its limit, OOM kills, CPU usage and throttling, pids, pressure |
| `process` | `/proc/self`, and with `scan` enabled `/proc/<pid>` | the agent's own memory, CPU, open files and threads, and with `scan` enabled the top consumers per family |

### Optional collectors

The collectors below are off by default. `CollectorsSettings::optional` lists the ones to run, and the TOML key is `collectors.optional`. A collector that is not listed does not run and declares nothing. `sysora_collectors::optional_catalog()` lists their metrics, and `catalog()` stays the list of the default ones.

| Name | Source | What it reports |
| --- | --- | --- |
| `memory-depth` | `/proc/meminfo`, `/proc/vmstat` | commit accounting, slab, dirty and writeback memory, page tables, corrupted memory, reclaim scan and efficiency, working set refaults and compaction stalls |
| `cpu-cores` | `/proc/stat` | usage, softirq and steal shares per core, and the busiest core |
| `disk-depth` | `/proc/diskstats` | discard and flush rates and latencies per disk |
| `raid` | `/proc/mdstat` | array state, disks, degraded disks, failed members and resync progress |
| `network-depth` | `/proc/net/snmp`, `/proc/net/netstat`, `/proc/net/softnet_stat` | UDP buffer errors, TCP listen overflows, timeouts and drops, IP errors and softnet drops and squeezes |
| `sockets` | `/proc/net/tcp`, `tcp6`, `udp`, `udp6` | TCP sockets by state, queue totals and maxima, accept queue, UDP sockets and queues |
| `conntrack` | `/proc/net/stat/nf_conntrack` | tracked connections and insert, drop and invalid rates |
| `units` | cgroup v2 tree | units by kind, populated and frozen cgroups, template instances and user slices, without D-Bus |
| `hardware` | `/sys/class/hwmon`, `thermal`, `power_supply`, `edac`, CPU throttling | temperatures, memory controller errors, thermal throttling events and power supply state |
| `http-checks` | operator-listed `http://` endpoints | up, status and latency of each endpoint, with a plain HTTP/1.1 client and no TLS |
| `git-changes` | `.git/HEAD` and `.git/logs/HEAD` of listed repositories | age of the last `HEAD` move and whether `HEAD` is detached, read without running git |
| `kernel-log` | `/dev/kmsg` | counters of OOM kills, block and filesystem errors, hardware errors, segfaults, lockups and allocation failures, and the typed events behind them, handed over in `CollectionReport::events`. Needs `CAP_SYSLOG` when `kernel.dmesg_restrict` is 1 |
| `systemd-units` | the system bus socket, through the `sysora-dbus` crate | units by active state, failed units by result, restarts in a window and flapping services, read with read-only calls. Needs the `dbus` cargo feature, off by default; without it the collector reports `unsupported` |
| `sock-diag` | one `NETLINK_SOCK_DIAG` dump per family a round, bounded by a deadline and a record limit, with checked parsing and no `unsafe` | TCP sockets by state, queue sums and maxima, full accept queues, retransmitting sockets |
| `journal` | one fixed `journalctl` call a round, with a cleared environment, a deadline and output and entry limits | entries by priority and by unit, failed and restarted units from the `MESSAGE_ID` of the journal, and, only when asked, redacted message text as host events. Needs the `journal` cargo feature, off by default; without it the collector reports `unsupported` |

`sysora_collectors::catalog()` lists every metric with its name, unit and kind. Names are dotted lower snake case, the unit follows the suffix (`_bytes`, `_percent`, `_seconds`, `_per_second`), and only counters end in `_total`.

Rates and percentages that need two readings are produced from the second round on. The interval of a rate is measured on a monotonic clock that each collector reads at its own turn, so a wall clock step, forwards or backwards, cannot distort a rate. The wall clock only stamps the samples.

A counter that goes backwards (a reset or a wrap) produces no value for that round and is never replaced by a zero. The collector records the interruption, and `CollectionReport::discontinuities` lists it so that the series can start a new segment instead of bridging the gap.

## Failure handling and capabilities

`CollectorSet` runs collectors in order and isolates them: an error or even a panic in one collector never affects the others. After `n` consecutive failures a collector is skipped for `min(2^(n-1), 32)` rounds, then retried, and one success resets the backoff.

The set keeps a capability registry that says why a source, or one signal of a source, produces no data:

- `available`: the source works.
- `degraded`: it works partly, or it worked before and now fails.
- `unsupported`: this kernel or host does not provide it (no PSI, cgroup v1, a counter the kernel does not print).
- `denied`: the agent lacks the permission to read it.
- `disabled`: the configuration turned it off.
- `stuck`: a read did not finish in time.

Every state carries a reason code and the time since it holds. `CollectorSet::capabilities` exposes the registry, `CollectorSet::status` reports the state of each collector, and `CollectionReport::changes` lists the transitions of a round, so an operator is told once when something changes and not every round.

A collector reports a signal it cannot provide through `CollectContext::notes`, and the set keeps it registered for as long as the collector keeps noting it. Nothing is invented in its place: the sample is absent and the registry says why. A file the kernel refuses is noted as `denied` with its path. A file that does not exist is not noted where the collector treats it as optional, such as `/sys/devices/system/cpu/online` for `load.per_core_1m`: the series is absent and the registry has no entry for it. Where a collector knows what the file feeds, it notes the absence instead: a missing `/proc/net/netstat` is `unsupported` for `net.tcp_retransmit_percent`, and a missing file under `/proc/pressure` is `unsupported` for the series of its resource.

`CollectorHealth` remains as a summary of the capability state: `Healthy` for `available`, `Degraded` for `degraded` and `stuck`, and `Unavailable` for `unsupported`, `denied` and `disabled`.

## Cost classes and cadence

Every collector kind declares a cost class, `CollectorKind::cost`, in the four classes of the [budgets page](../../docs/budgets.md#cost-classes-of-a-source). `memory`, `vmstat`, `pressure`, `load`, `uptime` and `cpu` are `C0`, the essential signals. `disk`, `network`, `tcp`, `limits` and `process` are `C1`. `filesystem` and `cgroup` are `C2`, the optional sources. No built-in collector is `C3` yet. A collector that is not a built-in kind is `C1` unless it is added with `CollectorSet::push_classified`.

Each source has a `SourcePlan`: a period, counted in rounds, and an optional pause. By default every source runs in every round, which is the schedule of v0.1. `CollectorSet::schedule` sets the plan of one source. A source with a period of `n` runs in the rounds that are multiples of `n`, so every source runs in the first round. A paused source never runs, and `CollectionReport::paused` names it, and who paused it and why, in every round, so a paused source is never mistaken for a source that measured nothing. When a pause ends the source runs in the next round. `CollectorSet::request` makes a source run in the next round whatever its period, once, and it overrides neither a pause nor the back-off of a failing source.

The back-off of a failing source counts rounds, not runs, so a source with a long period is retried at its next due round if the back-off ended before it. `CollectionReport::runs` lists the sources that ran, with their sample count, their duration and whether they failed, and `not_due` counts the sources that waited for their period. `CollectorStatus` carries the class, the period and the pause of each source.

```rust
use sysora_collectors::{CollectorKind, CollectorsSettings, CostClass, Pause, SourcePlan};

let mut collectors = CollectorsSettings::default().build();
assert_eq!(CollectorKind::Cgroup.cost(), CostClass::C2);

assert!(collectors.schedule("cgroup", SourcePlan::every(6)));
let pause = Pause::new("governor", "the agent is over its CPU budget");
assert!(collectors.schedule("filesystem", SourcePlan::paused(pause)));
assert!(!collectors.schedule("gpu", SourcePlan::every(2)));
```

## Caps and the agent's own usage

A collector that leaves things out because of a cap says so. `CollectContext::notes` has `capped`, the number of items a round did not measure, and `CollectionReport::capped` lists the collectors that did it, with the count: mounts beyond `filesystem.max_mounts`, cgroups beyond `cgroup.max_cgroups`, devices beyond `disk.max_devices` and interfaces beyond `network.max_interfaces`. Nothing is dropped silently, and the count is how a cap that is too small shows up.

`sysora_collectors::own` reads the resident memory (`self/statm`) and the CPU time (`self/stat`) of the process itself through `HostPaths`, so the self-measurement of the agent is as testable as any other source. `own::resident_memory` and `own::cpu_seconds` return an error when the file is missing, cannot be read or does not parse, and never a zero.

## Custom collectors

```rust
use sysora_collectors::{CollectContext, CollectError, Collector, CollectorSet};
use sysora_host::HostPaths;
use sysora_telemetry::{Metric, Sample, Timestamp, Unit};

const QUEUE_DEPTH: Metric = Metric::gauge("app.queue_depth", Unit::Count);

struct QueueCollector;

impl Collector for QueueCollector {
    fn name(&self) -> &'static str {
        "queue"
    }

    fn collect(&mut self, context: &CollectContext<'_>) -> Result<Vec<Sample>, CollectError> {
        Ok(vec![Sample::new(&QUEUE_DEPTH, 12.0, context.at)])
    }
}

let mut set = CollectorSet::new().with(QueueCollector);
let paths = HostPaths::system();
let report = set.collect(&paths, Timestamp::now());
assert_eq!(report.samples.len(), 1);
```

## Settings

```toml
enabled = ["memory", "cpu", "pressure", "filesystem", "disk", "network", "cgroup"]

[filesystem]
mounts_file = "self/mounts"
include_fstypes = ["ext4", "xfs", "overlay"]
exclude_mount_prefixes = ["/proc", "/sys", "/dev", "/var/lib/kubelet/pods"]
max_mounts = 64
probe_deadline = "1s"

[disk]
include_partitions = false
exclude_prefixes = ["loop", "ram", "fd", "sr"]
max_devices = 32

[network]
exclude_names = ["lo"]
exclude_prefixes = ["veth", "docker", "br-", "cni", "cali", "cilium"]
max_interfaces = 32

[cgroup]
include_self = true
paths = ["system.slice/docker-*.scope"]
max_cgroups = 16

[cgroup.names]
enabled = false
socket = "/var/run/docker.sock"
timeout = "500ms"
retry = "30s"
```

Every key is optional and unknown keys are rejected. `enabled` defaults to all collectors.

The `max_*` caps keep the number of series bounded on busy nodes. When a cap is hit the first entries in a stable order are kept and nothing fails. The filesystem cap counts measured mounts, so mounts that cannot be read do not use its slots, and a cap that leaves mounts unexamined marks the collector degraded. The cgroup cap does the same and names the cgroups it left out, and a configured path that does not exist is reported in the same note.

## Container names

A path in `paths` may contain `*`, which matches any run of characters inside one path component, so `system.slice/docker-*.scope` follows the containers that exist. It is expanded against the live tree on every round, matches directories only, sorts the matches by name and scans at most 4096 entries per directory. A pattern that matches nothing is not an error.

With `enabled = true` in `[cgroup.names]`, the collector sends one `GET /containers/json` request to the runtime's Unix socket and adds `container=<name>` to every series of a scope whose last path component is a container identifier: 64 lowercase hexadecimal digits, with an optional `docker-` or `libpod-` prefix and an optional `.scope` suffix. The `cgroup` label stays the path and the identity of the scope, so a series changes identity once, when its name first appears.

It is off by default, because access to the Docker socket is equivalent to root on the host. The lookup runs on a short-lived thread, and a round waits at most `timeout` for it. Names are cached, a container without one is looked up again at most once per `retry`, and a name is accepted only if it matches `[A-Za-z0-9][A-Za-z0-9_.-]{0,127}`. A failure leaves the series unnamed and marks the collector degraded with `not_present`, `permission_denied`, `deadline_exceeded` or `malformed`. It never stops the collector. It was run against Docker only, and Podman's compatible API is **Verify**.

## Process scan and cgroup discovery

Both are off by default. `[process] scan = true` makes the `process` collector read `/proc/<pid>` in tiers under a read count and a time budget, rank the top consumers of CPU, memory (RSS, and PSS for a few), storage I/O, descriptors and threads, and publish them as `process.*` series labelled with `pid`, `start` and `name`. `[cgroup.discovery] enabled = true` walks the cgroup tree under a depth and a directory cap and measures the busiest cgroups. What each pass could not read is stated, not zeroed: `Denied`, `Degraded` with `limited`, and the coverage series say how much was seen.

Both also produce scans for the entity graph. `CollectContext::observe` takes a `sysora_graph::Scan`, and `CollectionReport::scans` returns the scans of a round, with the completeness of each read, so a consumer can tell an empty result from an unread one.

## Containers and Kubernetes

Run the agent with `hostPID: true` and `hostNetwork: true` so `/proc` and `/proc/net` describe the node, and mount the host's `/sys/fs/cgroup` and root filesystem read-only. Then point `HostPaths` at the mounts, and read the mount table of the host's init process:

```toml
[filesystem]
mounts_file = "1/mounts"
```

Mount points are resolved below the host root, so the filesystem collector measures the node's disks and not the container's overlay. A private cgroup namespace makes the `self` cgroup the root of the container's own tree. When the agent reads the host's cgroup tree instead, `/proc/self/cgroup` can report the root cgroup, which the kernel marks by the absence of `cgroup.events`. That scope is labelled `root` and covers the whole host, and it is never presented as the agent's own.

## Limits

- The process scan ranks memory by RSS and reads PSS only for the few largest processes, reads processes in rotation when there are more than `max_reads` allows, and detects a reused pid at the next read of that pid. A non-root agent cannot read `io`, `fd`, `smaps_rollup` or namespace links of other users' processes. It has no `other` aggregate.
- Only cgroup v2 is supported. On a cgroup v1 host the `cgroup` collector reports itself `Unavailable`.
- Container names need a Docker or Podman compatible socket. CRI runtimes such as containerd and CRI-O are not supported, and their scopes keep the cgroup path as their only label.
- At most one name lookup thread exists. A connection that cannot even be opened can keep it blocked until the kernel returns, and every round reports that as `deadline_exceeded`.
- `statvfs` on a hung network filesystem blocks until the kernel gives up, so each mount is probed on a thread of a pool under `probe_deadline`. The pool keeps its threads between rounds and at most `max_mounts` of them idle. A mount that misses the deadline is reported as stuck and holds one blocked thread until the kernel returns the call, and it is not probed again until then; at most one thread per mount can be blocked.
- Each file is read up to 8 MiB. A larger file marks the collector degraded with the reason `limited`.
- A value that cannot be a measurement is rejected or omitted, and is never clamped: a load average that is not finite or is negative, a pressure average outside 0 to 100, and a `statvfs` count with its top bit set.
- The four time columns of `/proc/diskstats` are 32 bit in the kernel's output. A wrap is bridged by a modular difference only when the earlier value was in the upper half of the range and the new one in the lower half. Any other decrease, and any decrease of an operation or sector count, is a counter reset.
- In a container, load, task counts, `vmstat`, PSI and `meminfo` describe the host unless the runtime virtualizes them.
- Disk, network and mount names are taken as the kernel reports them, so their label values are only as stable as the kernel's naming.
