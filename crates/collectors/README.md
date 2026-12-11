# sysora-collectors

Collectors read Linux kernel interfaces and turn them into `sysora_telemetry::Sample`s.

They need no root, no network, no external commands and no eBPF: only files under `/proc`, `/sys` and the cgroup v2 tree. Every path goes through `sysora_host::HostPaths`, so the same code observes a bare-metal host, a virtual machine, a container, or a whole Kubernetes node from a `DaemonSet`, and the tests run against fake directory trees.

```rust
use sysora_collectors::{CollectContext, CollectorKind, CollectorsSettings};
use sysora_host::HostPaths;
use sysora_telemetry::Timestamp;

let mut collectors = CollectorsSettings::default().build();
assert_eq!(collectors.len(), CollectorKind::ALL.len());

let paths = HostPaths::system();
let report = collectors.collect(&CollectContext { paths: &paths, at: Timestamp::now() });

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
| `tcp` | `/proc/net/snmp` | established connections, retransmits, resets and errors |
| `limits` | `/proc/sys` | file handle, connection tracking and task table fill levels |
| `cgroup` | cgroup v2 files | memory working set against its limit, OOM kills, CPU usage and throttling, pids, pressure |
| `process` | `/proc/self` | the agent's own memory, CPU, open files and threads |

`sysora_collectors::catalog()` lists every metric with its name, unit and kind. Names are dotted lower snake case, the unit follows the suffix (`_bytes`, `_percent`, `_seconds`, `_per_second`), and only counters end in `_total`.

Rates and percentages that need two readings are produced from the second round on. A counter that goes backwards (a reset or a wrap) skips one round instead of producing a negative rate.

## Failure handling

`CollectorSet` runs collectors in order and isolates them: an error or even a panic in one collector never affects the others. After `n` consecutive failures a collector is skipped for `min(2^(n-1), 32)` rounds, then retried, and one success resets the backoff. Each collector reports a health state:

- `Healthy`: the last round succeeded.
- `Unavailable`: the source never worked here (no PSI, cgroup v1, no conntrack module). This is normal on some hosts and not an incident.
- `Degraded`: the source worked before, or failed in an unexpected way.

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
let report = set.collect(&CollectContext { paths: &paths, at: Timestamp::now() });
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
paths = ["system.slice/docker.service"]
max_cgroups = 16
```

Every key is optional and unknown keys are rejected. `enabled` defaults to all collectors.

The `max_*` caps keep the number of series bounded on busy nodes. When a cap is hit the first entries in a stable order are kept and nothing fails.

## Containers and Kubernetes

Run the agent with `hostPID: true` and `hostNetwork: true` so `/proc` and `/proc/net` describe the node, and mount the host's `/sys/fs/cgroup` and root filesystem read-only. Then point `HostPaths` at the mounts, and read the mount table of the host's init process:

```toml
[filesystem]
mounts_file = "1/mounts"
```

Mount points are resolved below the host root, so the filesystem collector measures the node's disks and not the container's overlay. A private cgroup namespace makes the `self` cgroup the root of the container's own tree.

## Limits

- Only cgroup v2 is supported. On a cgroup v1 host the `cgroup` collector reports itself `Unavailable`.
- `statvfs` on a hung network filesystem blocks until the kernel gives up. Remove `nfs`, `nfs4` and `cifs` from `include_fstypes` when their servers are unreliable.
- Disk, network and mount names are taken as the kernel reports them, so their label values are only as stable as the kernel's naming.
