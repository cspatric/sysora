# Configuration

The agent reads one TOML file, `sysora.toml`. Every key on this page is read by the agent in v0.1, and every default and limit comes from the code. The reasons for the format are in [ADR 0009](adr/0009-toml-configuration.md).

## How the file is loaded

- `sysora --config <PATH>` or the `SYSORA_CONFIG` environment variable names the file. Without either, the first file that exists of these is used: the user file, `$XDG_CONFIG_HOME/sysora/sysora.toml` or, when that variable is not set to an absolute path, `~/.config/sysora/sysora.toml`, and then `/etc/sysora/sysora.toml`. Root never reads the user file. When none exists, the built-in defaults apply. An explicit path that cannot be read or parsed is an error. So is an invalid file that the search finds, and the search does not go on to the next file. The user file is not in `0.1.0-alpha.1`, where only `/etc/sysora/sysora.toml` is searched. [`sysora init`](cli.md#init) writes the file.
- Every key has a default, except the ones that the tables mark as required: the `kind` of a sink, the `path` of a file sink, and the identity and condition keys of a custom rule, which [Writing custom rules](#writing-custom-rules) lists. An empty file, or no file, gives the default configuration. Write only what you change.
- An unknown key is an error at every level. A misspelled table or key stops the agent with a message that names the key, its position and the valid choices:

```text
error: invalid configuration: TOML parse error at line 1, column 2
  |
1 | [agnet]
  |  ^^^^^
unknown field `agnet`, expected one of `agent`, `paths`, `store`, `collectors`, `observers`, `models`, `sinks`, `status`, `recorder`, `hub`, `logging`, `schedule`, `budget`, `flow`
```

- The agent validates the whole configuration before it starts: an interval under 1 second, a `store.stale_after` under three intervals, `store.max_series = 0`, a file sink with an empty path or a zero `max_bytes`, an empty status path while the status file is enabled, an empty recorder path or a zero recorder `max_bytes` while the recorder is on, a zero model budget while models are enabled, an unknown log level, any invalid observer rule, a schedule whose floor, multiple and ceiling are not in order or that names a collector that does not exist, budget thresholds that are not in order, and flow limits out of range are all refused.
- Durations are strings such as `"500ms"`, `"10s"`, `"1m 30s"` or `"2h"`. The units are `ns`, `us`, `ms`, `s`, `m`, `h`, `d` and `w`, the numbers are whole, and a bare number is rejected. The same form is used by `--wait` on the command line.
- A list that you set replaces the built-in list. This holds for `collectors.enabled`, for the filter lists of each collector, and for `sinks`. Rules are the exception: custom rules are added to the default rules, as described in [Writing custom rules](#writing-custom-rules).
- The file is read at start and again when the agent receives `SIGHUP`, or when you run [`sysora reload`](cli.md#reload), which sends it. A reload applies the sections that can change while the agent runs and reports the others, which need a restart. A file that does not validate is not applied and the agent keeps the last good configuration. See [Reloading the configuration](#reloading-the-configuration).

`sysora config check` validates a file and exits 1 when it is invalid. `sysora config show` prints the effective configuration, the file merged over the defaults, as TOML. Both are described in [cli.md](cli.md).

| Table | What it controls |
| --- | --- |
| [`agent`](#agent) | the interval between rounds |
| [`paths`](#paths) | where `/proc`, `/sys` and the host root are, for containers that observe their node |
| [`store`](#store) | history kept per series, the series limit, and when idle series are dropped |
| [`collectors`](#collectors) | which collectors run, and their filters |
| [`observers`](#observers) | detector sections, default rules, custom rules and incident grouping |
| [`models`](#models) | whether to load the installed model pack, where it is, and the memory budget |
| [`sinks`](#sinks) | where records go |
| [`status`](#status) | the status file that `sysora status`, `sysora health`, `sysora agent start` and `sysora stop` use |
| [`recorder`](#recorder) | the trace of each round's input, for replay |
| [`logging`](#logging) | the level and the format of the agent's own logs |
| [`schedule`](#schedule) | how often each source runs, by cost class and by collector |
| [`budget`](#budget) | the CPU, memory, round and queue budgets that the governor holds the agent to |
| [`flow`](#flow) | the bounded queue of each sink, what a full queue drops, and the limits of delivery |
| [`privacy`](#privacy) | secret redaction of every record, and the egress policy for components that send data off the host |
| [`sampling`](#sampling) | a budget of findings per source, with counted drops |

## Reloading the configuration

`kill -HUP <pid>` and `sysora reload` make the agent read the file again. The agent validates the whole file first and builds the observers, the model pack and the sinks next to the running ones. Only when all of it is valid does it swap them, so a reload is applied as a whole or not at all. If the file does not parse or validate, if the model pack cannot be used, if a model that runs would no longer verify, or if a sink cannot be opened, the agent keeps running on the previous configuration, counts the failure in `agent.reload_failures_total`, writes the reason to the log and to the `reload` section of the status file, and raises the finding `agent.reload_failed`. The next reload that is not rejected clears that finding.

| Table | After a reload |
| --- | --- |
| `schedule` | Applied. The plan is made again for the current governor level. |
| `budget` | Applied. The governor takes the new limits and starts a new window. The level stays. |
| `flow` and `sinks` | Applied. The sinks that come from the file are replaced and the ones that an embedding program added are kept. What was queued for a replaced sink is delivered before it is closed, up to `flow.flush_timeout`. |
| `observers` | Applied. The statistical observers are built again, so a finding that one held open is cleared once, with the reason `the configuration was reloaded`, and they learn again. The history in the store stays. |
| `models` | Applied. The pack is read and every digest checked at every reload, even when the table did not change, so a pack that you replaced on disk is picked up by a reload. If only the pack changed, only the model observers are replaced. A pack that fails its checks, or a model that stops verifying, is not swapped in while models run. |
| `agent`, `paths`, `store`, `collectors`, `graph`, `investigation`, `status`, `recorder`, `hub`, `logging`, `privacy`, `sampling`, `trust` | Not applied. They are read at start, so change them and restart. A reload lists them as needing a restart, and the running values stay. |

The result of the last reload is in the `reload` section of the status file and in the output of `sysora reload`. A reload is refused while the agent replays a trace. The series `agent.reloads_total` and `agent.reload_failures_total` count the attempts ([observability.md](observability.md#configuration-reloads)).

## What the file does not control

The agent in v0.1 reads kernel interfaces and writes its own files. The one optional exception is [container names](#collectorscgroupnames), which sends a read request to the container runtime's socket. It runs no command, restarts no service and changes nothing on the host, so the file has no setting for privileges, autonomy or remediation. `agent.mode`, `[remediation]` and `[reasoner]` are refused as unknown keys, because nothing would act on them. There is no `sudo` switch, and the agent does not need a privileged user to do what it does today.

Acting on the host is built as separate libraries, and the agent does not use them. [Security](security.md#executor-controls) describes the executor, whose catalog now holds four actions: three cgroup limits and process termination, each with a dry run and a rollback. [ADR 0018](adr/0018-operator-authority-in-a-policy-file.md) puts the operator's authority in a policy file that only root can write, `/etc/sysora/policy.toml`, with no `sudo` switch in it, and the file has its own strict parser, which `sysora policy check` runs. That file is not part of `sysora.toml`, the agent does not read it, and only a binary built with the `harness` feature has commands that use it, as [`policy`](cli.md#audit-policy-action-and-session) and `action` in the command line reference. The levels from L0 observe to L4 execute are defined in [Security](security.md#autonomy-levels), and the agent stays at L0 and L1.

The complete default configuration, as `sysora config show` prints it, is:

```toml
[agent]
interval = "10s"

[paths]
root = "/"
proc = "/proc"
sys = "/sys"

[store]
capacity_per_series = 360
max_series = 4096
stale_after = "10m"
owner_quota = 0

[store.tiers]
enabled = true
metrics = [
    "mem.available_bytes",
    "mem.used_percent",
    "swap.used_percent",
    "fs.avail_bytes",
    "fs.used_percent",
    "fs.inodes_used_percent",
    "cpu.usage_percent",
    "load.per_core_1m",
    "agent.memory_rss_bytes",
]
max_series = 64

[store.baselines]
enabled = false
path = "/var/lib/sysora/baselines.bin"
save_every = "10m"

[collectors]
enabled = [
    "memory",
    "vmstat",
    "pressure",
    "load",
    "uptime",
    "cpu",
    "filesystem",
    "disk",
    "network",
    "tcp",
    "limits",
    "cgroup",
    "process",
]
optional = []

[collectors.filesystem]
mounts_file = "self/mounts"
include_fstypes = [
    "ext2",
    "ext3",
    "ext4",
    "xfs",
    "btrfs",
    "zfs",
    "f2fs",
    "vfat",
    "exfat",
    "ntfs",
    "ntfs3",
    "nfs",
    "nfs4",
    "cifs",
    "fuseblk",
    "virtiofs",
    "overlay",
]
exclude_mount_prefixes = [
    "/proc",
    "/sys",
    "/dev",
    "/run/containerd",
    "/run/docker",
    "/var/lib/docker",
    "/var/lib/containerd",
    "/var/lib/kubelet/pods",
    "/var/lib/kubelet/plugins",
    "/tmp/containerd-mount*",
]
max_mounts = 64
probe_deadline = "1s"

[collectors.disk]
include_partitions = false
exclude_prefixes = [
    "loop",
    "ram",
    "fd",
    "sr",
]
max_devices = 32

[collectors.network]
exclude_names = ["lo"]
exclude_prefixes = [
    "veth",
    "docker",
    "br-",
    "cni",
    "flannel",
    "cali",
    "cilium",
    "lxc",
    "virbr",
    "tunl",
    "kube-",
    "weave",
    "vxlan",
    "nodelocaldns",
]
max_interfaces = 32

[collectors.cgroup]
include_self = true
paths = []
max_cgroups = 16

[collectors.cgroup.names]
enabled = false
socket = "/var/run/docker.sock"
timeout = "500ms"
retry = "30s"

[collectors.cgroup.discovery]
enabled = false
max_depth = 4
max_walked = 2048
top = 8
every = 6

[collectors.cpu_cores]
max_cpus = 32

[collectors.kernel_log]
max_records_per_round = 4096
max_events_per_round = 64

[collectors.units]
max_units = 1024

[collectors.systemd_units]
socket = "/run/dbus/system_bus_socket"
timeout = "2s"
max_units = 4096
max_property_units = 64
max_tracked_units = 1024
flap_restarts = 3
flap_window = "10m"
unit_names = false
max_named_units = 16

[collectors.journal]
executables = [
    "/usr/bin/journalctl",
    "/bin/journalctl",
]
timeout = "3s"
max_entries_per_round = 2000
max_output_bytes = 4194304
unit_labels = false
max_units = 16
capture_messages = false
capture_max_priority = 3
max_messages_per_round = 8
message_bytes = 256

[collectors.sock_diag]
timeout = "1s"
max_sockets = 262144

[collectors.http_checks]
endpoints = []

[collectors.git]
repositories = []

[collectors.process]
scan = false
every = 3
top_k = 8
max_listed = 200000
max_reads = 4096
max_tracked = 16384
time_budget = "50ms"
detail = 16
pss = 1
descriptors = 16
max_descriptors = 128
sockets = true
max_sockets = 8192
mounts = true
files = []
growth_window = "5m"

[graph]
enabled = false
max_entities = 20000
max_edges = 100000
max_inferred_edges = 2000
max_bytes = 25165824
timeline_events = 8192
edge_ttl = "10m"
ended_retention = "5m"
short_lived = "30s"
peer_addresses = "hashed"

[investigation]
enabled = false
max_concurrent = 2
probe_budget = "250ms"
cpu_budget = "2s"
wall_budget = "1m"
core_share = 0.1
max_probes = 32
allow_sensitive = false
log_files = []
cases_dir = "/var/lib/sysora/cases"
max_cases = 50

[observers.threshold]
enabled = true
defaults = true
disable = []
rules = []

[observers.forecast]
enabled = true
defaults = true
disable = []
rules = []

[observers.anomaly]
enabled = true
defaults = true
disable = []
rules = []

[observers.shift]
enabled = true
defaults = true
disable = []
rules = []

[observers.incidents]
cooldown = "2m"
min_severity = "warning"
max_members = 64

[models]
enabled = true
dir = "/usr/share/sysora/models"
memory_budget_mb = 100
calibration = "pack"
warmup = "1d"
host_quantile = 0.99
host_margin = 1.0
raise_after = 2
clear_after = 3
cooldown = "0s"
state = "/var/lib/sysora/model-state.json"

[[sinks]]
kind = "stdout"

[status]
enabled = true
path = "/run/sysora/status.json"

[recorder]
enabled = false
path = "/var/lib/sysora/trace.jsonl"
max_bytes = 67108864
keep = 3

[logging]
level = "info"
format = "text"

[schedule.classes.C0]
every = 1
floor = 1
ceiling = 1

[schedule.classes.C1]
every = 1
floor = 1
ceiling = 2

[schedule.classes.C2]
every = 1
floor = 1
ceiling = 4

[schedule.classes.C3]
every = 1
floor = 1
ceiling = 8

[schedule.collectors]

[budget]
governor = true
cpu_percent = 1.0
memory_mb = 100
round_share = 0.5
queue_fill = 0.5
window = "1m"
windows_to_degrade = 3
windows_to_recover = 3
degrade_above = 0.8
recover_below = 0.6
hard_cap = 1.5
windows_to_exit = 3

[flow]
sink_queue_records = 1024
drop = "oldest"
settle = "250ms"
flush_timeout = "2s"

[privacy]
external_upload = false
redact_secrets = true
mask_ip_addresses = false
mask_emails = false
high_entropy = true
entropy_min_length = 28
entropy_threshold = 4.0
extra_secret_keys = []
allowed_destinations = []

[sampling]
enabled = false
window = "10s"
budget_per_window = 1000
max_sources = 64
max_one_in = 1024

[trust]
keys = []
require_signed_models = false
```

## `agent`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `interval` | duration | `"10s"` | Time between rounds. At least `"1s"`. Hysteresis counts rounds, so a longer interval slows raising and clearing in wall-clock time. `store.stale_after` must be at least three times this value, and `sysora health` calls the status file stale after three intervals. |

## `paths`

The collectors and the environment detection read every file through these three paths and never through a hard-coded one. On a normal host leave them alone. A container that observes its node points them at the node's mounts, as in [Observing a node from a container](#observing-a-node-from-a-container).

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `root` | path | `"/"` | Prefix for absolute host paths: the mount points that the filesystem collector measures with `statvfs`, and marker files such as `/.dockerenv` that environment detection looks for. |
| `proc` | path | `"/proc"` | Where procfs is. Collectors read `meminfo`, `stat`, `diskstats`, `net/dev` and the other files here. Environment detection reads `cpuinfo`, the cgroup text and the hostname here. |
| `sys` | path | `"/sys"` | Where sysfs is. Collectors read `block`, `class/net` and the cgroup v2 hierarchy under `fs/cgroup` here. Environment detection reads the DMI files under `class/dmi/id` here. |

## `store`

The store keeps recent points of every series in bounded ring buffers. Observers read their windows from it.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `capacity_per_series` | integer, at least 1 | `360` | Points kept per series. At the default interval of 10 seconds, 360 points are one hour. A shift rule needs `baseline + recent` points, and a model needs `window` points per feature, so those rules stay quiet if this is smaller. |
| `max_series` | integer, above 0 | `4096` | Series kept. A sample for a new series over the limit is rejected and counted in `agent.samples_rejected_total`. |
| `stale_after` | duration | `"10m"` | A series with no new point for this long is dropped. A finding on a series that stops reporting is cleared with the summary "stopped reporting" when the series leaves the store. At least three times `agent.interval`. |

| `owner_quota` | integer, 0 or more | `0` | Series that one source may hold. Each collector, the observers and the agent itself are owners. A sample for a new series over the quota is rejected and counted in `agent.caps_hit_total` with the cap `store.owner_quota`, and the other owners are not affected. `0` sets no quota. |

At the defaults the points of all series take at most 360 × 4096 × 16 bytes, about 22.5 MiB, because a point is 16 bytes. That is an upper bound computed from the type, not a measurement of the agent's resident memory.

### `store.tiers`

Coarser history for a short list of series, kept next to the raw ring buffers. Each bucket holds the minimum, the maximum, the sum and the count of the points in it, so a mean is exact and a short spike is not averaged away. There are two resolutions: 1 minute buckets for 24 hours, and 10 minute buckets for 7 days.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | boolean | `true` | Keep the tiers. Their memory is reserved only as buckets fill. |
| `metrics` | list of metric names | the nine in the block above | Metrics that get tiers. Every series of a listed metric is tracked, up to `max_series`. |
| `max_series` | integer, above 0 | `64` | Tier series kept. A series over the limit is not tiered and is counted in `agent.caps_hit_total` with the cap `store.tiers.max_series`. |

A bucket takes 32 bytes, so the most that 64 series can hold is 64 × (1440 + 1008) × 32 bytes, 4.78 MiB, which is checked when the file is loaded and shown in the status file. The governor suspends the tiers at the Minimal and Safe levels: nothing is recorded and nothing is saved while they are suspended, and the status file says so. The [budgets page](budgets.md) explains why the layout is not the one of the first plan.

### `store.baselines`

Saves the tiers to a file so that the history survives a restart, and loads it at start. It is off by default because the agent of a regular user cannot write `/var/lib/sysora`.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | boolean | `false` | Load the file at start and save it while running and when the agent stops. It needs `store.tiers.enabled`. |
| `path` | path | `"/var/lib/sysora/baselines.bin"` | The file. It is written to `<path>.tmp` and renamed, so a crash never leaves half a file. The unit of the repository has this directory as its `StateDirectory`. |
| `save_every` | duration, at least `"1m"` | `"10m"` | How often to save. |

The file has a header with its schema and a SHA-256 of its content, and the agent reads at most 32 MiB of it. A file that is missing, damaged, written by another schema, or kept for other resolutions is not used: the agent starts with empty tiers and the status file says which of the four it was and why. The agent does not delete it, and the next save replaces it. A baseline file is a copy of values of the host, so it should be as private as the records are. It is not a trace and `sysora replay` does not read it.

## `collectors`

`enabled` lists the collectors that run. Each collector isolates its own failures: one that fails is skipped for a few rounds with a growing back-off, up to 32 rounds, and the others keep running. A collector whose data source is missing on the host or cannot be read, and that has never worked, reports itself unavailable instead of failing. A collector that is not listed does not run and is declared `disabled` in the capability registry, with the reason `disabled_by_configuration`.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | array of strings | all 13 collectors | The collectors to run. The order in the file does not matter. An unknown name is an error. |

| Collector | Reads | Metrics |
| --- | --- | --- |
| `memory` | `<proc>/meminfo` | `mem.*`, `swap.*` |
| `vmstat` | `<proc>/vmstat` | `vm.*` |
| `pressure` | `<proc>/pressure/cpu`, `memory`, `io` | `pressure.*` |
| `load` | `<proc>/loadavg`, `<sys>/devices/system/cpu/online` | `load.*` |
| `uptime` | `<proc>/uptime` | `host.uptime_seconds` |
| `cpu` | `<proc>/stat` | `cpu.*` |
| `filesystem` | the mounts file under `<proc>`, then `statvfs` under `<root>` | `fs.*` |
| `disk` | `<proc>/diskstats`, `<sys>/block` | `disk.*` |
| `network` | `<proc>/net/dev`, `<sys>/class/net/<name>/operstate` | `net.*` per interface |
| `tcp` | `<proc>/net/snmp`, `<proc>/net/netstat` | `net.tcp_*` |
| `limits` | `<proc>/sys/fs/file-nr`, `<proc>/sys/net/netfilter/nf_conntrack_*`, `<proc>/loadavg`, `<proc>/sys/kernel/pid_max`, `threads-max` | `kernel.*` |
| `cgroup` | `<proc>/self/cgroup` when `include_self` is true, cgroup v2 files under `<sys>/fs/cgroup`, and the container runtime's socket when `names` is enabled | `cgroup.*` |
| `process` | `<proc>/self/statm`, `stat`, `status`, `fd`, and with `scan` enabled `<proc>/<pid>/stat`, `cgroup`, `io`, `fd`, `smaps_rollup`, `ns/net`, `ns/mnt` and `<proc>/<pid>/net/{tcp,tcp6,udp,udp6}`, `mountinfo` | `agent.memory_rss_bytes`, `agent.cpu_percent`, `agent.open_files`, `agent.threads`, and with `scan` enabled `process.*` |

Rates and percentages that depend on the previous round, such as `cpu.usage_percent` and every `*_per_second` metric, appear from the second round. The full list of metrics, with their units and labels, is in [Observability](observability.md#what-the-v01-agent-collects).

### `collectors.optional`

The collectors in this list run in addition to the ones in `enabled`. They are off by default, because the experiment that decides whether a group of signals joins the default set (E2 in the [research plan](research-plan.md)) has not run. A collector that is not listed does not run, has no series and is not declared in the capability registry, so `sysora status` is the same as without it. A listed collector that cannot work reports `unsupported`, `denied` or `degraded` with a reason, and never a zero. Each runs after the 13 core collectors, in the order of the table, and isolates its failures like them.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `optional` | array of strings | `[]` | The optional collectors to run. An unknown name is an error. |

| Name | Reads | Metrics |
| --- | --- | --- |
| `memory-depth` | `<proc>/meminfo`, `<proc>/vmstat` | `mem.committed_bytes`, `mem.commit_limit_bytes`, `mem.commit_ratio`, `mem.slab_*`, `mem.dirty_bytes`, `mem.writeback_bytes`, `mem.page_tables_bytes`, `mem.hardware_corrupted_bytes`, `vm.direct_reclaim_scan_pages_per_second`, `vm.kswapd_scan_pages_per_second`, `vm.reclaim_efficiency_percent`, `vm.workingset_refaults_per_second`, `vm.compaction_stalls_per_second` |
| `cpu-cores` | `<proc>/stat` | `cpu.core_usage_percent`, `cpu.core_softirq_percent`, `cpu.core_steal_percent`, `cpu.core_iowait_percent`, `cpu.busiest_core_percent` |
| `disk-depth` | `<proc>/diskstats`, `<sys>/block`, with the keys of [`collectors.disk`](#collectorsdisk) | `disk.discard_*`, `disk.flush_*` |
| `raid` | `<proc>/mdstat` | `raid.*` |
| `network-depth` | `<proc>/net/snmp`, `<proc>/net/netstat`, `<proc>/net/softnet_stat` | `net.udp_*`, `net.tcp_listen_*`, `net.tcp_timeouts_per_second`, `net.softnet_*` and more, see [`network-depth`](observability.md#network-depth) |
| `sockets` | `<proc>/net/tcp`, `tcp6`, `udp`, `udp6` | `net.tcp_sockets`, `net.tcp_*queue*`, `net.udp_sockets`, `net.udp_recv_queue_*` |
| `conntrack` | `<proc>/net/stat/nf_conntrack` | `net.conntrack_*` |
| `units` | the cgroup v2 tree under `paths.cgroup`, with the keys of [`collectors.units`](#collectorsunits) | `unit.*` |
| `systemd-units` | the system bus socket, with the keys of [`collectors.systemd_units`](#collectorssystemd_units). Needs a build with the `dbus` cargo feature. | `systemd.*` |
| `journal` | one `journalctl` call a round, with the keys of [`collectors.journal`](#collectorsjournal). Needs a build with the `journal` cargo feature. | `journal.*` |
| `sock-diag` | one `NETLINK_SOCK_DIAG` dump for IPv4 and one for IPv6 a round, with the keys of [`collectors.sock_diag`](#collectorssock_diag) | `net.tcp_diag_*` |
| `hardware` | `<sys>/class/hwmon`, `<sys>/class/thermal`, `<sys>/class/power_supply`, `<sys>/devices/system/edac`, `<sys>/devices/system/cpu` | `hw.*` |
| `http-checks` | the endpoints of [`collectors.http_checks`](#collectorshttp_checks) | `http.check_*` |
| `git-changes` | the repositories of [`collectors.git`](#collectorsgit) | `git.*` |
| `kernel-log` | `/dev/kmsg` under the host root, `<proc>/sys/kernel/random/boot_id` | `kernel.log_*_total`. Needs `CAP_SYSLOG` when `kernel.dmesg_restrict` is 1, see [Kernel log](deployment.md#kernel-log). |

The meaning of each metric, the kernel documentation it follows and the states it can report are in [Optional collectors](observability.md#optional-collectors).

```toml
[collectors]
optional = ["memory-depth", "cpu-cores"]

[collectors.cpu_cores]
max_cpus = 16
```

The settings of an optional collector are in a table named after it, with the hyphen written as an underscore.

#### `collectors.cpu_cores`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `max_cpus` | integer | `32` | The number of cores that get labeled series, the lowest numbered first. `0` keeps only `cpu.busiest_core_percent`. A host with more cores is reported as `degraded` with the reason `limited`. |

#### `collectors.kernel_log`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `max_records_per_round` | integer | `4096` | The most records read from `/dev/kmsg` in one round. A value of `0` reads one record and a value above `65536` is capped to it. What is left is read in the next round. |
| `max_events_per_round` | integer | `64` | The most events kept in one round. A value of `0` keeps one and a value above `1024` is capped. Events over the cap are counted in `kernel.log_events_unreported_total`. |
| `position_file` | string | unset | An absolute path of a file where the position in the kernel log is kept, for example `/var/lib/sysora/kernel-log.position`, so that a restart resumes where the agent stopped. The directory must exist and be writable, and the agent never creates it. Unset keeps the position in memory only. Checked at start when `kernel-log` is in `optional`. |

#### `collectors.units`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `max_units` | integer | `1024` | The most cgroup directories visited in a round. A value of `0` visits one and a value above `8192` is capped. A larger tree is reported as `degraded` with the reason `limited`. |

#### `collectors.systemd_units`

Used only when `systemd-units` is in `optional`, and then validated at start. The collector exists only in a build with the `dbus` cargo feature; without it the name is accepted and the collector reports `unsupported`. It connects to the system bus and calls read-only methods, see [`systemd-units`](observability.md#systemd-units) and [The system bus](deployment.md#the-system-bus).

```toml
[collectors]
optional = ["systemd-units"]

[collectors.systemd_units]
unit_names = true
max_named_units = 8
```

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `socket` | string | `"/run/dbus/system_bus_socket"` | The absolute path of the bus socket, resolved below `paths.root`. |
| `timeout` | duration | `"2s"` | One deadline for the whole round: connecting, listing and reading properties. Between `100ms` and `10s`. |
| `max_units` | integer | `4096` | The most units classified. A manager that lists more makes the round `degraded` with the reason `limited`. From 1 to 16384. |
| `max_property_units` | integer | `64` | The most services whose properties are read in a round, three calls each. Failed and restarting services come first. From 1 to 256. |
| `max_tracked_units` | integer | `1024` | The most services whose restart counter is followed, with 32 readings each. From 1 to 4096. |
| `flap_restarts` | integer | `3` | The increase of `NRestarts` inside `flap_window` from which a service is flapping. From 2 to 100. |
| `flap_window` | duration | `"10m"` | The window of `systemd.restarts_in_window`, `systemd.flapping_units` and `systemd.units_started_recently`. Between `1m` and `24h`. |
| `unit_names` | boolean | `false` | Report unit names in the label `unit` of `systemd.unit_failed`, `systemd.unit_restarts` and `systemd.unit_age_seconds`. Names are host data that you may treat as sensitive. |
| `max_named_units` | integer | `16` | The most units named when `unit_names` is true. From 1 to 64. |

An unknown key and a value out of its range fail the configuration, and `sysora config check` reports the key.

#### `collectors.journal`

Used only when `journal` is in `optional`, and then validated at start. The collector exists only in a build with the `journal` cargo feature; without it the name is accepted and the collector reports `unsupported`. It starts `journalctl` once a round with fixed arguments, see [`journal`](observability.md#journal) and [The journal](deployment.md#the-journal).

```toml
[collectors]
optional = ["journal"]

[collectors.journal]
unit_labels = true
max_units = 32
```

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `executables` | array of strings | `["/usr/bin/journalctl", "/bin/journalctl"]` | The absolute paths to try, in order. The first one that is an executable file is started, and `PATH` is never searched. From 1 to 8 paths. |
| `directory` | string | unset | An absolute path of a journal directory, resolved below `paths.root` and passed as `--directory`. Unset reads the journal of the host. |
| `timeout` | duration | `"3s"` | One wall-clock deadline for the whole call. The child is killed when it passes. Between `100ms` and `30s`. |
| `max_entries_per_round` | integer | `2000` | The most entries counted in a round. Past it the child is killed and the rest is read in the next rounds. From 1 to 100000. |
| `max_output_bytes` | integer | `4194304` | The most bytes read from the output in a round. From 4096 to 67108864. |
| `unit_labels` | boolean | `false` | Count entries by unit in `journal.unit_entries_total`. Unit names are host data that you may treat as sensitive. |
| `max_units` | integer | `16` | The most different unit names used as labels. From 1 to 256. |
| `capture_messages` | boolean | `false` | Read the text of messages, redact it and hand it over as host events, which the agent logs. Off, the text is not even requested from `journalctl`. |
| `capture_max_priority` | integer | `3` | The highest priority number whose messages are captured: 0 is `emerg`, 3 is `err`, 5 is `notice`. From 0 to 5, because the agent logs at `info` and would read its own lines. |
| `max_messages_per_round` | integer | `8` | The most messages captured in a round. From 1 to 64. |
| `message_bytes` | integer | `256` | The most bytes kept of a message, cut on a character boundary after redaction. From 16 to 4096. |

An unknown key and a value out of its range fail the configuration, and `sysora config check` reports the key.

#### `collectors.sock_diag`

Used only when `sock-diag` is in `optional`, and then validated at start. See [`sock-diag`](observability.md#sock-diag) for what is counted.

```toml
[collectors]
optional = ["sock-diag"]

[collectors.sock_diag]
timeout = "500ms"
max_sockets = 100000
```

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `timeout` | duration | `"1s"` | One wall-clock deadline for the two dumps of a round. Past it the round is `stuck`. Between `50ms` and `10s`. |
| `max_sockets` | integer | `262144` | The most records a round examines. Past it the counts are partial and the round is `degraded` with `limited`. From 1 to 8388608. |

An unknown key and a value out of its range fail the configuration, and `sysora config check` reports the key.

#### `collectors.http_checks`

Used only when `http-checks` is in `optional`, and then validated at start: a bad endpoint fails the configuration.

```toml
[collectors]
optional = ["http-checks"]

[[collectors.http_checks.endpoints]]
name = "web"
url = "http://127.0.0.1:8080/health"
timeout = "1s"
```

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `endpoints` | array of tables | `[]` | At most 8. |
| `endpoints.name` | string | required | 1 to 32 letters, digits, `_` or `-`, unique. It becomes the label `endpoint`. |
| `endpoints.url` | string | required | `http://` followed by an IP address or `localhost`, an optional port and an optional path. `https://`, user information, a query and a fragment are refused. |
| `endpoints.timeout` | duration | `"1s"` | Above zero and at most `5s`. |

#### `collectors.git`

Used only when `git-changes` is in `optional`, and then validated at start.

```toml
[collectors]
optional = ["git-changes"]

[[collectors.git.repositories]]
name = "app"
path = "/srv/app"
```

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `repositories` | array of tables | `[]` | At most 4. |
| `repositories.name` | string | required | 1 to 32 letters, digits, `_` or `-`, unique. It becomes the label `repo`. |
| `repositories.path` | string | required | The absolute path of the working tree, or of a bare repository, under the host root. |

### `collectors.filesystem`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `mounts_file` | string | `"self/mounts"` | The mount table to read, relative to `paths.proc`. Use `"1/mounts"` in a pod with `hostPID`, so that the node's mounts are read and not the pod's. |
| `include_fstypes` | array of strings | `ext2`, `ext3`, `ext4`, `xfs`, `btrfs`, `zfs`, `f2fs`, `vfat`, `exfat`, `ntfs`, `ntfs3`, `nfs`, `nfs4`, `cifs`, `fuseblk`, `virtiofs`, `overlay` | Only mounts of these filesystem types are measured. |
| `exclude_mount_prefixes` | array of strings | `/proc`, `/sys`, `/dev`, `/run/containerd`, `/run/docker`, `/var/lib/docker`, `/var/lib/containerd`, `/var/lib/kubelet/pods`, `/var/lib/kubelet/plugins`, `/tmp/containerd-mount*` | Mount points at or below one of these paths are skipped. An entry that ends in `*` matches every mount point that starts with the text before the star, so `/tmp/containerd-mount*` covers the temporary mounts that containerd names with a random number. |
| `max_mounts` | integer | `64` | At most this many mounts are measured. Mounts that cannot be read do not use up these slots, and a cap that leaves mounts unexamined marks the collector degraded with the counts. |
| `probe_deadline` | duration | `"1s"` | How long a round waits for one batch of `statvfs` calls, all together. The first batch holds up to `max_mounts` mounts. When some of them are skipped, the next batch takes as many mounts as are still missing and starts a new deadline, so a round can wait for several deadlines. A mount that does not answer in time is reported as stuck, is not probed again while its earlier call is still blocked, and is measured again once that call returns. |

A block device that is mounted in several places is measured once, at its first mount.

The temporary mounts that containerd creates while it works on images are skipped by default. On a Docker host that was observed for a day, four of them were mounted read-only for about ten minutes, and the `storage.read_only` rule raised a warning for each. A filesystem that is read-only by design and is not covered by an exclusion, such as a read-only root of a container, still raises that warning, because the rule looks at the state of the mount and not at a change of state.

An `overlay` mount other than `/` that the agent may not read is noted as `denied` on its own series, and the collector is not marked degraded. An overlay answers `statvfs` with the figures of the filesystem under its upper directory (checked on a Linux 7.0 kernel, by mounting an overlay in an unprivileged user namespace and comparing the two `statfs` results), and that filesystem has its own mount. A non-root agent meets this with the root filesystems of containers when the runtime keeps its storage outside the default `/var/lib/docker`, which the default `exclude_mount_prefixes` does not cover. Every other failure, and a denied `/`, still degrades the collector.

### `collectors.disk`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `include_partitions` | boolean | `false` | When `false`, only whole block devices, those listed under `<sys>/block`, are measured, not their partitions. If `<sys>/block` does not exist, partitions cannot be told apart and every device is kept. |
| `exclude_prefixes` | array of strings | `loop`, `ram`, `fd`, `sr` | Devices whose name starts with one of these are skipped. |
| `max_devices` | integer | `32` | At most this many devices are measured. |

### `collectors.network`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `exclude_names` | array of strings | `lo` | Interfaces with exactly one of these names are skipped. |
| `exclude_prefixes` | array of strings | `veth`, `docker`, `br-`, `cni`, `flannel`, `cali`, `cilium`, `lxc`, `virbr`, `tunl`, `kube-`, `weave`, `vxlan`, `nodelocaldns` | Interfaces whose name starts with one of these are skipped. The defaults hide the virtual interfaces of containers and overlay networks. |
| `max_interfaces` | integer | `32` | At most this many interfaces are measured. |

### `collectors.cgroup`

The collector needs cgroup v2. If `<sys>/fs/cgroup/cgroup.controllers` does not exist, it reports itself unavailable and the other collectors continue.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `include_self` | boolean | `true` | Measure the cgroup that the agent runs in. Its series carry `cgroup="self"`. |
| `paths` | array of strings | `[]` | More cgroups to measure, as paths below the cgroup v2 root, for example `"system.slice/docker.service"`. Each series carries the path in the `cgroup` label. A `*` inside a component matches any run of characters, see [Wildcards in cgroup paths](#wildcards-in-cgroup-paths). A path with `..` in it is ignored. A path without `*` that does not exist, or is not a directory, marks the collector degraded, see [What the cgroup collector reports](#what-the-cgroup-collector-reports). |
| `max_cgroups` | integer | `16` | At most this many cgroups are measured, the agent's own included. When more are selected, the first ones are kept, in the order of `paths` and by name within one wildcard, and the round says how many were left out. |
| `names` | table | see [`collectors.cgroup.names`](#collectorscgroupnames) | Container names, off by default. |
| `discovery` | table | see [`collectors.cgroup.discovery`](#collectorscgroupdiscovery) | Bounded walk of the cgroup tree, off by default. |

#### Wildcards in cgroup paths

A `*` in a path stands for any run of characters, including none, inside one path component. It never matches a `/`. There is no `**`, no `?` and no character class, and a `?` or a `[` is an ordinary character. `system.slice/docker-*.scope` selects every container scope that Docker creates under the systemd cgroup driver.

- The pattern is expanded against the live cgroup tree on every round. A container that starts is measured from the first round that sees its directory, and one that is gone stops being measured, with no restart.
- Only directories match, and a symbolic link is not followed.
- The matches of one pattern are sorted by name, so the selection stays the same from round to round while nothing changes.
- A directory is scanned for at most 4096 entries. The limit is fixed in the code. A pattern that reaches it marks the collector degraded, see below.
- A cgroup that several paths select is measured once.
- The `cgroup` label of an expanded scope is its matched path below the cgroup root, for example `system.slice/docker-<id>.scope`.
- A pattern that matches nothing is not an error and gives no note, because a host without containers is a normal state.
- A pattern with `..` in it is ignored, like a literal path.

#### What the cgroup collector reports

A round is marked degraded, with one note, in the cases below. The series of every cgroup that can be read are still reported.

| Case | Code | Example of the note |
| --- | --- | --- |
| A file of one cgroup cannot be read | the code of the error | `cgroup <path>: <error>` |
| The agent may not list a directory that a wildcard walks through | `permission_denied`, or `faulted` for another error | `cannot list system.slice: permission denied` |
| A path without `*` does not exist, or is not a directory | `not_present` | `1 configured cgroup directory not found: system.slice/docker-gone.scope` |
| More cgroups are selected than `max_cgroups` | `limited` | `max_cgroups is 3: 2 cgroups not measured: <path>, <path>` |
| A wildcard met a directory with more than 4096 entries | `limited` | `1 wildcard path reached the scan limit of 4096 entries per directory, so cgroups may be missing: pods/*` |
| The container name lookup failed | see [`collectors.cgroup.names`](#collectorscgroupnames) | `container names on <socket>: <error>` |

The collector set keeps one degradation per source and round, so all the findings of a round are joined into one note, separated by `; `, and the note carries the code of its first finding, in the order of the table. A note names at most three paths per finding and counts the rest, as in `5 configured cgroup directories not found: a, b, c and 2 more`, so it stays short however many paths are configured. A path with `..` in it is ignored without a note.

`sysora status` prints the note in the `REASON` column of its capabilities table, and `sysora doctor` prints it as a warning. The source is available again on the first round that has no finding. A container that is recreated has a new identifier, so a literal path with the old one is reported on every round until you change it, and a wildcard follows the new container without any change.

### `collectors.cgroup.names`

Container names are off by default. When they are on, the collector asks the container runtime for its list of containers and adds each container's name to the series of its scope.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | boolean | `false` | Look up container names. When `false`, the agent opens no socket and the series carry only the `cgroup` label. |
| `socket` | path | `"/var/run/docker.sock"` | The Unix socket of the runtime's HTTP API. It is used as written and is not moved below `paths.root`. It must not be empty when `enabled` is `true`. |
| `timeout` | duration | `"500ms"` | The longest a lookup may take, from connecting to the last byte. A round never waits longer for it. It must be greater than zero when `enabled` is `true`. |
| `retry` | duration | `"30s"` | The shortest time between two lookups while a container has no name. |

`sysora config check` refuses an enabled table with an empty `socket` or a zero `timeout`. A disabled table is not validated.

The agent needs permission to connect to the socket, and that permission is powerful. Read the Container names section of [Deployment](deployment.md) before you turn this on.

- **What is looked up.** Only the last component of a `cgroup` label is considered. It must be exactly 64 lowercase hexadecimal characters, with an optional `docker-` or `libpod-` prefix and an optional `.scope` suffix: `system.slice/docker-<id>.scope` for Docker with the systemd cgroup driver, `machine.slice/libpod-<id>.scope` for Podman, or `docker/<id>` for the cgroupfs driver. Everything else gets no lookup and no name, among it `cri-containerd-<id>.scope`, `self` and `root`.
- **The request.** One `GET /containers/json`, sent as HTTP/1.0 with `Connection: close`. The answer is read to the end of the connection, and an answer larger than 4 MiB or with a status other than 200 is refused. Only the `Id` and `Names` of each entry are used. The agent sends nothing else and changes nothing in the runtime.
- **Names.** A name is used only if it matches `[A-Za-z0-9][A-Za-z0-9_.-]{0,127}`, because names come from outside the agent. One leading `/` is removed first, since Docker lists names with it, and a name that still contains a `/` is skipped, so a link alias such as `/db/alias` is never chosen. A container whose names are all refused, or that the runtime does not list, stays unnamed and produces no note.
- **The label.** The name becomes a second label, `container=<name>`, on every series of that scope. The `cgroup` label stays the path and stays the identity. The names are resolved before the scopes are read, so the first round already carries them when the lookup succeeds.
- **Identity.** A series is identified by its metric and all its labels. When a lookup fails and a later one succeeds, the series of that scope change identity once: the series without `container` ends and the one with it begins, without history. Rates are not lost, because they are tracked by the cgroup path.
- **Cache and retry.** Names are cached by container identifier, and the entry of a container that is no longer selected is dropped. A scope that looks like a container and has no name causes a lookup at most once per `retry`, and when every scope has a name the agent makes no connection at all. A container that is renamed while it runs keeps its first name until it is recreated.
- **Failures.** A failed lookup never stops the collector. The scopes are read without names, and the round carries one degradation: `not_present` when the socket does not exist or nothing listens on it, `permission_denied` when the agent may not open it, `deadline_exceeded` when the lookup did not finish within `timeout` or an earlier lookup is still running, `malformed` when the answer has a status other than 200, is not valid JSON or is too large, and `faulted` for any other error. The note repeats on every round while a container stays unnamed after a failure, and it stops when a lookup succeeds.
- **Time.** The lookup runs on its own short-lived thread, named `sysora-container-names`, so a socket that accepts a connection and never answers delays a round by at most `timeout`. Only one such thread exists at a time: while it has not returned, no second one is started and the round reports `deadline_exceeded`. A connection that cannot even be opened, because the socket's queue is full, can keep that thread waiting, and it is reported on every round until it returns.
- **Runtimes.** The agent speaks the Docker Engine API. Podman's compatible API is expected to answer the same request, which is **Verify**, see below. CRI runtimes are not supported: the agent does not talk to containerd, CRI-O or the kubelet, so the scopes of a Kubernetes node keep the cgroup path as their only label.

The lookup was run against the Docker Engine API on one host with the systemd cgroup driver and cgroup v2. Podman's compatible API, rootless Podman and the cgroupfs driver are covered by tests against a fake server only. **Verify** them before you rely on them.

### `collectors.cgroup.discovery`

Discovery walks the cgroup tree breadth first, hands the directories to the entity graph and measures the busiest ones. It is off by default.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | boolean | `false` | Walk the tree. When `false`, no directory outside `paths` is listed. |
| `max_depth` | integer | `4` | Levels below the cgroup root that are listed, from 1 to 8. A directory at the last level that has subdirectories makes the walk `capped`. |
| `max_walked` | integer | `2048` | Directories that one walk may visit, from 16 to 65536. |
| `top` | integer | `8` | How many of the discovered cgroups with the largest `memory.current` are measured like `paths`, from 0 to 64. They count against `max_cgroups` and come after the configured paths, and a cgroup that is already measured is not measured twice. |
| `every` | integer | `6` | A walk happens every this many rounds, from 1 to 360. |

The root is not ranked. A directory that cannot be read stays in the result and marks the walk partial, a cut by `max_depth` or `max_walked` marks it capped, and a root that cannot be read marks it unavailable. A walk that is not complete marks the collector `degraded` with the reason `limited` and says how far it got, and the entity graph records the same state as a gap, so a missing cgroup is never taken as absent.

### `collectors.process`

The process scan is off by default. With `scan = false` the collector publishes only the `agent.*` series. See [The process scan](observability.md#the-process-scan) for what is published and how it is ranked.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `scan` | boolean | `false` | Run the scan. |
| `every` | integer | `3` | A pass happens every this many rounds, from 1 to 360. On the other rounds the collector publishes no scan series and repeats the notes of the last pass. |
| `top_k` | integer | `8` | Series per family and pass, from 1 to 64. The process series are bounded by `8 * top_k + 4`. |
| `max_listed` | integer | `200000` | Entries of the process directory that are listed, from 1000 to 4194304. A longer listing is cut and the pass says so. |
| `max_reads` | integer | `4096` | File operations per pass, from 16 to 65536. Half of them are for tier 0. |
| `max_tracked` | integer | `16384` | Processes that keep state between passes, from 16 to 262144. More processes are still handed to the graph but are not ranked. |
| `time_budget` | duration | `"50ms"` | When it ends, the pass reads nothing more. It is checked between reads, so one slow read can end after it. From 1ms to 5s. |
| `detail` | integer | `16` | Processes whose `io` and descriptor count are read per pass, from 0 to 256. |
| `pss` | integer | `1` | Processes whose `smaps_rollup` is read per pass, from 0 to 32. |
| `descriptors` | integer | `16` | Processes whose descriptor table is read per pass to link them to sockets, mounts and `files`, from 0 to 1024. |
| `max_descriptors` | integer | `128` | Entries read from one descriptor table, from 1 to 65536 when `descriptors` is above 0. A longer table is cut and the report is marked incomplete. |
| `sockets` | boolean | `true` | Read the socket tables of the network namespaces that the scan meets, at most four a pass. |
| `max_sockets` | integer | `8192` | Sockets kept from one table, from 16 to 262144. |
| `mounts` | boolean | `true` | Read `mountinfo` of the mount namespaces that the scan meets, at most two a pass. |
| `files` | array of strings | `[]` | At most 32 absolute paths that the scan treats as entities, so that processes holding them open are linked to them. Nothing in them is read. |
| `growth_window` | duration | `"5m"` | Time constant of the smoothed memory growth, from 10s to 24h. |

The scan needs no privilege beyond what the agent already has. As a non-root user it reads `stat` and `cgroup` of every process, and `io`, `fd`, `smaps_rollup` and the namespace links only for its own user's processes. What it cannot read is reported per series, not as zero. `sysora config check` refuses a value outside its range.

## `graph`

The entity graph is off by default. It holds the processes, cgroups, mounts, files, sockets and descriptors that the [process scan and the cgroup discovery](observability.md#the-process-scan) report, and the edges between them. It lives in memory only and is bounded. See [ADR 0028](adr/0028-entity-graph-and-attribution.md).

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | boolean | `false` | Build the graph from the scans of each round. |
| `max_entities` | integer | `20000` | Entities kept, from 64 to 200000. When it is reached, ended entities go first, then the least recently seen, and pinned entities stay. |
| `max_edges` | integer | `100000` | Observed edges kept, from 64 to 1000000. |
| `max_inferred_edges` | integer | `2000` | Inferred edges kept, from 0 to 100000. Nothing in the agent produces them, see [investigation](investigation.md#what-is-not-built). |
| `max_bytes` | integer | `25165824` | Estimated memory of the graph, from 65536 to 268435456. |
| `timeline_events` | integer | `8192` | Changes kept in the timeline, from 0 to 1000000. |
| `edge_ttl` | duration | `"10m"` | An edge that no complete scan confirmed for this long is marked stale. At least 1s and longer than `short_lived`. |
| `ended_retention` | duration | `"5m"` | How long an ended entity or edge stays queryable. At least 1s. |
| `short_lived` | duration | `"30s"` | An entity that ended within this time of its start is counted as short lived. Above zero. |
| `peer_addresses` | string | `"hashed"` | `hashed` keeps remote socket peers as keyed hashes, `clear` keeps the addresses. |

## `investigation`

The investigation is off by default. It needs `graph.enabled = true` and `collectors.process.scan = true`, and `sysora config check` refuses it otherwise. When an incident of warning severity or worse is open, the agent runs a bounded [investigation](investigation.md) with read-only probes and writes a case file.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | boolean | `false` | Open investigations for incidents. |
| `max_concurrent` | integer | `2` | Investigations at the same time, from 1 to 2. |
| `probe_budget` | duration | `"250ms"` | Time of one probe, from 1ms to 250ms. |
| `cpu_budget` | duration | `"2s"` | Thread CPU time of one investigation, from 10ms to 2s. |
| `wall_budget` | duration | `"1m"` | Wall time of one investigation, from 1s to 60s. |
| `core_share` | float | `0.1` | The share of one core that the investigation may use, above 0 and at most 0.1. The investigation waits to keep within it. |
| `max_probes` | integer | `32` | Probes per investigation, from 1 to 64. |
| `allow_sensitive` | boolean | `false` | Allow the probes of the read-only sensitive class: descriptors, kernel stacks, mount tables, socket owners and log tails. |
| `log_files` | array of strings | `[]` | At most 16 absolute paths that the log tail probe may read. |
| `cases_dir` | string | `"/var/lib/sysora/cases"` | Where case files are written. It must be absolute. |
| `max_cases` | integer | `50` | Case files kept, from 1 to 500. The oldest `case-*.json` files go first, and nothing else in the directory is touched. |

## `observers`

Four detector sections and one incident section. The detectors are described in [observers.md](observers.md).

Each of `observers.threshold`, `observers.forecast`, `observers.anomaly` and `observers.shift` takes the same four keys.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | boolean | `true` | Run this detector. A disabled section is not validated. |
| `defaults` | boolean | `true` | Use the built-in rules of this detector. The shift detector has none. |
| `disable` | array of strings | `[]` | Ids of built-in rules to drop. An id that matches no rule is ignored. |
| `rules` | array of tables | `[]` | Custom rules. See [Writing custom rules](#writing-custom-rules). |

A detector with no rules left is not started, so it does not appear in the status file. With the defaults, three detectors run: `threshold`, `forecast` and `anomaly`.

### `observers.incidents`

Findings of the same domain are grouped into one incident. See [Incidents](observers.md#incidents-and-cooldown).

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `cooldown` | duration | `"2m"` | An incident is resolved when all its findings are cleared and no new finding of its domain has been raised for this long. A condition that returns on a schedule longer than this opens a new incident each time, so set it above the period to keep one incident and count the returns ([incidents](observers.md#incidents-and-cooldown)). |
| `min_severity` | string | `"warning"` | The lowest severity that joins an incident: `"info"`, `"warning"` or `"critical"`. Findings below it are still written as records. |
| `max_members` | integer | `64` | Findings held by one incident. When it is full, cleared findings are dropped to make room. If every member is still active, a new finding is not added, but it is still written as a record. |

## `models`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | boolean | `true` | Load the model pack at start. `false` skips loading, and the status reports `disabled`. |
| `dir` | path | `"/usr/share/sysora/models"` | The directory with `manifest.toml` and the `.safetensors` weight files. When this key is left at its default and that directory does not exist, the command line uses `share/sysora/models` under the prefix of its own executable, such as the directory of an npm platform package, if it holds a `manifest.toml` ([ADR 0021](adr/0021-model-pack-next-to-the-binary.md)). `sysora config show` and `sysora doctor` print the directory in use. A missing directory is not an error: the agent runs on its statistical observers and `sysora doctor` reports it as information. A pack that is present but invalid is reported in the status file, and the agent keeps running. |
| `memory_budget_mb` | integer, above 0 | `100` | Memory that the loaded models may use together, in MiB (1 MiB is 1,048,576 bytes). Models load in manifest order until the budget is used up, and one that does not fit is rejected whole. Must be above 0 while models are enabled. |
| `calibration` | string | `"pack"` | `"pack"` judges every score with the thresholds of the pack, as before. `"host"` also learns what the scores of each output look like on this host and holds findings back while it does, see [Calibrating a model per host](observers.md#calibrating-a-model-per-host). |
| `warmup` | duration | `"24h"` | Only with `calibration = "host"`. How long each output learns before it may raise a finding, counted in time between scored rounds. Between `"1m"` and `"30d"`, and at least 40 rounds at `agent.interval`, so that each quarter of it holds enough readings. The default is not tuned: the [replay study](evaluation.md#replaying-recordings-with-host-calibration) did not find a setting that helps. |
| `host_quantile` | number | `0.99` | Only with `"host"`. The quantile of the learned scores that sets the host limit. Above 0.5 and below 1. |
| `host_margin` | number | `1.0` | Only with `"host"`. The host limit is the learned quantile times this. From 1 to 10. A limit of 1 or more means the output can never alert, and the status and `doctor` say so. |
| `raise_after` | integer, at least 1 | `2` | Consecutive rounds at or above a threshold before a model finding is raised. Applies in both modes. |
| `clear_after` | integer, at least 1 | `3` | Consecutive rounds below the threshold before it is cleared. Applies in both modes. |
| `cooldown` | duration, at most `"7d"` | `"0s"` | After a model finding clears, a new one for the same output waits this long. `"0s"` is no cooldown. Applies in both modes. |
| `state` | path | `"/var/lib/sysora/model-state.json"` | Only with `"host"`. Where the learned state is kept, see below. |

With `calibration = "host"` the learned state is saved in `state` every 10 minutes and when the agent stops, so a restart continues the warm-up and keeps what was learned. The file is written to `<state>.tmp` with mode 0600, synced and renamed. It holds a version, a time, and for each output a key (the SHA-256 of the model file, a colon and the output name), the numbers of the warm-up and the learned quantile, never a host name. It is at most 4 MiB and 256 entries. A file that is missing, damaged, larger than that or of another version is ignored, and so is an entry whose model file changed (another digest), whose `warmup` or `host_quantile` changed, or that is inconsistent: the output starts warming again, and the status counts what was ignored. The agent does not delete the file, and the next save replaces it. A replay never reads or writes it. A change to these keys is picked up by a reload and carries what is learned over. `sysora status` shows the state, see [the status page](cli.md#reading-the-status).

The default of `calibration = "pack"` keeps what ran before: two rounds to raise, three to clear, no cooldown and no file.

The npm packages, the release tarballs and the container image carry the pack `sysora-trained` from `0.1.0-alpha.3` ([the model card](../models/sysora-trained/README.md)). The format and the loader are described in [observers.md](observers.md#the-model-pack).

[ADR 0004](adr/0004-host-model-memory-budget.md) calls this key `models.host_budget_mb`. The implemented name is `memory_budget_mb`.

## `sinks`

`sinks` is an array of tables, one per destination. Every record goes to every sink. A sink that fails drops that round's records and is retried on the next round, and `agent.sink_errors_total` counts the loss.

The default is one `stdout` sink. A `[[sinks]]` entry in your file replaces that default, so list `stdout` again if you still want it. `sinks = []`, written before any table header, discards records. `sysora doctor` warns about that.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `kind` | string | required | `"stdout"` or `"file"`. |

For `kind = "file"`:

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `path` | path | required | The JSON lines file. The directory is created if it is missing. |
| `max_bytes` | integer, above 0 | `67108864` (64 MiB) | When a write would take the file past this size, the file is rotated first. |
| `keep` | integer | `3` | Rotated files kept, named `<path>.1` (newest) to `<path>.<keep>`. The oldest is deleted. With `0`, the file is deleted at rotation and no history is kept. |

`kind = "stdout"` has no other keys.

## `status`

The agent rewrites the status file after every round, and once more when it stops with `running` set to false. The write is atomic: a temporary file, then a rename. `sysora status` prints it, and `sysora health` reads it. The report names the process of the agent in `pid`, and `sysora agent start` and `sysora stop` find the agent through it, see [`agent stop` and `stop`](cli.md#agent-stop-and-stop).

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | boolean | `true` | Write the status file. With `false`, `sysora status` has nothing to read, `sysora health` always fails, and `sysora agent start` and `sysora stop` refuse to run, because they cannot find the agent. |
| `path` | path | `"/run/sysora/status.json"` | Where to write it. The directory is created if the agent may. In a container with a read-only root filesystem, mount a writable volume there. `sysora agent start` creates the directory and a probe file in it before it starts the agent, and refuses when that fails. |

## `recorder`

The recorder writes the samples and the series interruptions of every round to a trace, so that `sysora replay` can run the analysis on them again. It is off by default. The trace format, what it costs and what a replay can and cannot test are in [Recording and replay](recording.md).

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | boolean | `false` | Record each round. |
| `path` | path | `"/var/lib/sysora/trace.jsonl"` | The trace file. The directory is created if it is missing. Every run starts a new file, and the file of the previous run becomes `<path>.1`. |
| `max_bytes` | integer, above 0 | `67108864` (64 MiB) | When a round would take the file past this size, the file is rotated first, and the new file starts with its own header so that it replays alone. |
| `keep` | integer | `3` | Rotated files kept, named `<path>.1` (newest) to `<path>.<keep>`. With `0`, the file is deleted at rotation. |

A trace holds label values such as mount points, device names and the host name, so protect it like a log. At the default interval a trace grows by about 19 MB a day, and the defaults keep between 10 and 14 days, depending on how full the current file is.

A recorder that cannot write is counted in the status, logged once and tried again on the next round. It does not stop the agent. A path that cannot be opened at start is an error, as for a file sink.

## `hub`

The uplink to a [Hub](hub.md). It is off by default, and a section that is left at its defaults is not written by `sysora config show`. It takes effect only in a build with the `uplink` cargo feature: a build without it refuses `enabled = true` at start with a message that names the feature, so a host never silently stops sending.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | boolean | `false` | Connect to the Hub. Requires `address`. |
| `address` | string | `""` | The Hub as `host:port`. |
| `server_name` | string | `""` | The name the Hub certificate must carry. Empty uses the host part of `address`. |
| `identity` | path | `"/var/lib/sysora/hub/identity.pem"` | The identity `sysora hub join` writes. It must be mode `0600`. |
| `spool_dir` | path | `"/var/lib/sysora/hub/spool"` | The on-disk spool. Created with mode `0700`. |
| `spool_max_mb` | integer, 1 to 4096 | `32` | The spool is dropped from the oldest segment when it passes this. |
| `spool_max_records` | integer, 16 to 10000000 | `100000` | The same, in records. |
| `queue_max_records` | integer, 16 to 65536 | `1024` | The in-memory queue before the spool. |
| `batch_max_records` | integer, 1 to 4096 | `256` | Most records in one batch. The limit the Hub announces applies too. |
| `connect_timeout` | duration, 1s to 10m | `"10s"` | Time to connect and finish the TLS handshake. |
| `io_timeout` | duration, 1s to 10m | `"30s"` | Time for one read or write. |
| `backoff_min` | duration | `"1s"` | First wait after a failure. |
| `backoff_max` | duration, up to 1h | `"5m"` | Longest wait between attempts. |
| `redaction` | string | `"strict"` | `"strict"` or `"none"`, see [what leaves the host](hub.md#what-leaves-the-host). |
| `send_status` | boolean | `false` | Send the status snapshot of the agent to the Hub every `status_period`, only while the link is up. |
| `status_period` | duration, 10s to 24h | `"60s"` | How often a status snapshot is due. |
| `send_cases` | boolean | `false` | Send each case file an investigation finishes, at most 60 per minute. |

`send_status` and `send_cases` carry more host detail than findings do, so they need the [egress policy](#privacy) to allow the Hub address: an address on the local machine always passes, and any other must be listed in `privacy.allowed_destinations` or `privacy.external_upload` must be `true`. Otherwise the configuration is refused with a message that names the key and the address. Findings and incidents are forwarded without this check, as they were before the two keys existed. Both keys do nothing unless `enabled` is `true`, and the bounds are in [status and case files](hub.md#status-and-case-files).

A `[hub]` table with an unknown key is an error like any other.

## `logging`

The agent's own logs go to stderr and never to stdout, where the records are.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `level` | string | `"info"` | One of `"error"`, `"warn"`, `"info"`, `"debug"`, `"trace"`. Anything else is refused. |
| `format` | string | `"text"` | `"text"` or `"json"`. |

## `schedule`

The schedule says how often each source runs. Every collector belongs to a [cost class](budgets.md#cost-classes-of-a-source), C0 to C3, and a source runs every `n` rounds, where `n` is its multiple of `agent.interval`. With no `[schedule]` table every source runs in every round, as in v0.1. A source that waits for its period leaves its series without a new point until it runs. The governor widens or pauses sources at its levels and never takes a multiple outside the floor and the ceiling of the source, see [The governor](budgets.md#the-governor).

A class has the keys below in `[schedule.classes.C0]` to `[schedule.classes.C3]`, and a collector can override any of them for itself in `[schedule.collectors.<name>]`, where the name is one of the collectors that [`collectors.enabled`](#collectors) lists. A table names only the keys it changes: the rest comes from the class, and the class from the defaults.

| Key | Type | Meaning |
| --- | --- | --- |
| `every` | integer | The multiple of `agent.interval` at which the source runs. |
| `floor` | integer | The smallest multiple that the source may have. |
| `ceiling` | integer | The largest multiple that the source may have. The governor stretches a source up to this value and never beyond. |

| Class | `every` | `floor` | `ceiling` |
| --- | --- | --- | --- |
| `C0` | 1 | 1 | 1 |
| `C1` | 1 | 1 | 2 |
| `C2` | 1 | 1 | 4 |
| `C3` | 1 | 1 | 8 |

The values must satisfy `1 <= floor <= every <= ceiling <= 360`, and a collector name that does not exist is refused with the list of valid names. A C0 source has a ceiling of 1 by default, so the governor cannot slow the essential signals, and raising it is an explicit choice. A collector that you raise to a multiple of 6 at the default interval is measured once a minute, and the store treats its series as fresh for that long.

```toml
[schedule.classes.C2]
every = 3

[schedule.collectors.filesystem]
every = 6
ceiling = 12
```

## `budget`

The budget is what the governor holds the agent to. It is the envelope of the [budgets page](budgets.md#the-envelope), measured on the agent process itself. The governor groups rounds into windows, gives each window a verdict, and moves the agent between four levels, see [The governor](budgets.md#the-governor).

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `governor` | boolean | `true` | Turn the governor on. With `false` the agent never changes level, still measures itself and still reports the series, and the budgets only describe it. |
| `cpu_percent` | number, above 0 | `1.0` | The CPU budget of the whole process, as a percentage of one core. |
| `memory_mb` | integer, above 0 | `100` | The memory budget in MiB, without models. The memory that the loaded models report is added to it. |
| `round_share` | number, above 0, at most 1 | `0.5` | The share of `agent.interval` that a round may take. |
| `queue_fill` | number, above 0, below 1 | `0.5` | The fill of the fullest sink queue that counts as pressure. |
| `window` | duration | `"1m"` | The length of a window. A window has at least 3 rounds, so a short window with a long interval is rounded up to 3 rounds. |
| `windows_to_degrade` | integer, at least 1 | `3` | Windows in a row above `degrade_above` that move the agent from normal to conserve, and windows in a row above 1.0 that move it from conserve to minimal. |
| `windows_to_recover` | integer, at least 1 | `3` | Calm windows in a row that move the agent one level back. A recent relapse multiplies it. |
| `degrade_above` | number | `0.8` | The share of a budget above which a window is warm. |
| `recover_below` | number | `0.6` | The share of every budget below which a window is calm. |
| `hard_cap` | number | `1.5` | The share of a budget at which one window moves the agent to the safe level. |
| `windows_to_exit` | integer, at least 1 | `3` | Windows in a row at the hard cap of the memory in the safe level after which the agent exits so that its supervisor restarts it. |

The thresholds must satisfy `0 < recover_below < degrade_above < 1 < hard_cap`. The agent exits with the status of a failure when the governor asks it to, and the reason is in `stopped_reason` of the status file, see [Status file](../crates/agent/README.md#status-file).

## `flow`

Every sink has a bounded queue and a thread of its own, so a slow or stuck sink cannot hold back a round. A full queue drops records and counts them, see [Bounded flow](budgets.md#bounded-flow).

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `sink_queue_records` | integer, 1 to 16384 | `1024` | The records that the queue of each sink holds. A record is estimated at 4 KiB for the memory budget. |
| `drop` | string | `"oldest"` | What a full queue drops: `"oldest"` makes room by dropping the oldest record, `"newest"` drops the new one. |
| `settle` | duration, at most `"5s"` | `"250ms"` | How long a round waits, at most, for a sink that was idle to take its records, so that they are delivered when the round returns. A sink that is still busy is not waited for. `"0s"` never waits. |
| `flush_timeout` | duration, above zero, at most `"60s"` | `"2s"` | How long stopping the agent waits for the queues to drain. A sink that does not finish is given up, and its records are counted as abandoned. |

## `privacy`

Every record the agent publishes passes through the redaction engine of the `sysora-redact` crate before a sink sees it, and so do the incidents of the status file. The engine masks values, not whole records: a secret becomes `[REDACTED:<kind>]` and the rest of the text stays. What it detects, what it misses and how it was measured is in the [crate README](../crates/redact/README.md). `sysora redact` runs the same engine on text from standard input, see [cli.md](cli.md#redact).

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `external_upload` | boolean | `false` | Whether a component that sends data off the host may use a destination that is neither local nor listed in `allowed_destinations`. The stock agent has no network sink, so today the key is read by the components that will add one. |
| `redact_secrets` | boolean | `true` | Mask secrets in records. `false` publishes the text as the observers produced it. |
| `mask_ip_addresses` | boolean | `false` | Also mask IPv4 and IPv6 addresses, except loopback and unspecified ones. |
| `mask_emails` | boolean | `false` | Also mask e-mail addresses. |
| `high_entropy` | boolean | `true` | Mask long random looking strings that have no prefix and no key name. It has known false positives, see the crate README. |
| `entropy_min_length` | integer, 16 to 256 | `28` | Shortest run the entropy rule looks at. |
| `entropy_threshold` | number, 2.0 to 6.0 | `4.0` | Shannon entropy in bits per character that a run must reach. |
| `extra_secret_keys` | array of strings | `[]` | Up to 64 more field names whose values are secret, each 2 to 64 letters, digits, dots, dashes, underscores or spaces. Names are compared without case, dashes, underscores and dots, and a name that ends in one of them matches. |
| `allowed_destinations` | array of strings | `[]` | Up to 256 egress rules: an exact host, `*.example.com` (not the apex itself), an IP address or a CIDR range, each with an optional `:port`. Local destinations are always allowed. |

The status file shows the effect in its `privacy` block: the two switches, `records_changed` and `masked`, the number of masks by kind. It never holds the masked text.

## `sampling`

A source that produces more events than the agent can use should not fill the sinks. With sampling on, every source has a window and a budget of accepted events per window. In the stock agent the sources are the observers, and the events are their findings: findings over the budget are dropped and counted, and incident records are never sampled, so incidents stay complete. `Agent::sampling` hands the same board to code that embeds the agent and reads a high volume stream. The status file lists each source in its `sampling` block with `offered`, `accepted`, `dropped`, the current `one_in` and the counts of the window, and `diverted_to_other` for names beyond `max_sources`.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | boolean | `false` | Turn sampling on. While it is off every event is accepted and nothing is counted. |
| `window` | duration, 1s to 1h | `"10s"` | The length of one budget window. |
| `budget_per_window` | integer, at least 1 | `1000` | Most events accepted per source in a window. |
| `max_sources` | integer, 1 to 1024 | `64` | Source names tracked. Further names share one `other` source. |
| `max_one_in` | integer, 1 to 65536 | `1024` | The most the sampler thins a source that stays over budget: it then accepts one event in this many. |

## `trust`

Which signatures the agent accepts on a model pack. A pack is signed by one detached Ed25519 signature over its `manifest.toml`, stored beside it as `manifest.toml.sig`, and the manifest lists the SHA-256 of every weight file, so the signature covers the whole pack. The check is made by the `sysora-trust` crate: when the agent loads the pack, in `models verify`, in `models install` and in `models pull`. [ADR 0043](adr/0043-distribution-trust.md) records the design.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `keys` | array of strings | `[]` | Up to 16 public keys, each `ed25519:` and 64 hexadecimal digits, that may sign a pack. The keys that this build of Sysora carries are added to them. That built-in list holds the project key `ed25519:e7b29ec01bb40d7c575cd4f86d90eb08748e44b41063a4e84b558d02add5ebc7` (id `9d99c37a9d7e5069`), which signs the pack in `models/sysora-trained`, so the pack that releases ship needs no setting. |
| `require_signed_models` | boolean | `false` | Refuse a pack that has no valid signature by a trusted key. The agent then runs without it, as it does for any pack that fails the check. |

A signature that is present and does not verify refuses the pack whatever `require_signed_models` says, and that includes a signature by a key that is neither built in nor listed in `keys`: a pack that you signed yourself with `sysora models sign` needs your public key in `keys`. A pack with no signature file loads as before unless `require_signed_models` is set. To rotate a key, list the new key beside the old one, sign new packs with the new key, and remove the old key once no pack that it signed remains in use. `sysora models pull` adds `--trusted-key` for the keys of a single pull, see [cli.md](cli.md#models-pull). The key id that the commands print is the first 8 bytes of the SHA-256 of the key, in hexadecimal.

## Tooling file

The MCP client and server read their own file, `tooling.toml`, and not `sysora.toml`. The agent rejects keys it does not know, and it does not link the MCP crate, so these settings cannot live in its file. The file is read by `sysora mcp` (a binary built with the `mcp` feature), next to the configuration (`~/.config/sysora/tooling.toml`, then `/etc/sysora/tooling.toml`) or from `--tooling`. It is strict: an unknown key, a repeated name, a literal credential or a non-loopback bind without tokens is an error. When no file exists the defaults apply and no server is configured.

```toml
[limits]
max_tools = 256

[[servers]]
name = "files"
kind = "stdio"
command = "/usr/local/bin/example-mcp-server"
args = ["--stdio"]
read_only_paths = ["/opt/example"]
sandbox = "required"
[servers.env]
LEVEL = "info"

[[servers]]
name = "remote"
kind = "http"
url = "http://127.0.0.1:8080/mcp"
bearer = "file:/etc/sysora/remote.token"

[serve]
bind = "127.0.0.1:7777"
audit_log = "/var/lib/sysora/mcp-audit.jsonl"
repository = "/srv/checkout"
max_connections = 16
[[serve.tokens]]
name = "ops"
sha256 = "0000000000000000000000000000000000000000000000000000000000000000"
requests_per_minute = 60
max_response_bytes = 262144
```

| Key | Meaning |
| --- | --- |
| `limits.*` | Bounds of the client: `max_message_bytes` (1 MiB), `max_tools` (256), `max_description_bytes` (8 KiB), `max_schema_bytes` (32 KiB), `max_result_bytes` (256 KiB), `max_pages` (8), `request_timeout_secs` (30), `max_stderr_bytes` (64 KiB). Each has a range that is checked |
| `servers[].name` | Lowercase letters, digits, `-` and `_`. Unique |
| `servers[].kind` | `stdio` or `http` |
| `command`, `args`, `env` | A stdio server. `env` is the complete environment it gets, nothing is inherited |
| `read_only_paths` | Absolute paths that a sandboxed stdio server can read |
| `sandbox` | `required` (the default) starts the server inside the sandbox and refuses if no backend reaches the namespace tier. `disabled` starts it as a plain child with the explicit environment, and is for servers you trust |
| `url`, `bearer` | An `http://` URL (`https` is refused). `bearer` is `env:NAME` or `file:/absolute/path` (mode 0600, at most 4 KiB). A literal token is an error. A non-loopback host needs `allow_plaintext_remote = true` |
| `serve.bind` | The address of `sysora mcp serve --http`. A non-loopback address needs at least one token and `allow_remote_plaintext = true` |
| `serve.tokens[]` | `name`, `sha256` of the token (64 hex digits, from `sysora mcp token`), `requests_per_minute` (60) and `max_response_bytes` |
| `serve.audit_log`, `serve.repository`, `serve.max_connections` | The audit file, the repository the code tools read, and the connection cap (1 to 256) |

Wherever a default is shown above, `sysora-mcp` is the source and its tests fix it. [ADR 0048](adr/0048-mcp-client-and-read-only-server.md) explains the choices.

## Writing custom rules

A rule watches one metric. If it names no labels, it applies to every series of that metric and keeps separate state for each, so a rule on `fs.used_percent` produces one finding per mount. The metrics that exist are listed in [Observability](observability.md#what-the-v01-agent-collects). A model that is loaded adds `model.score`.

These keys are the same for every kind of rule.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `id` | string | required for threshold rules, otherwise empty (and refused) | Names the rule. Unique within its detector. A custom rule with the id of a default rule replaces it. |
| `description` | string | required for threshold rules, otherwise empty | The start of the finding's summary. Always set it. |
| `metric` | string | required for threshold rules, otherwise empty (and refused) | The exact metric name. |
| `labels` | table of strings | `{}` | Only series that carry all of these labels, with these values, are watched. |
| `domain` | string | required for threshold rules, otherwise `"other"` | `"memory"`, `"cpu"`, `"storage"`, `"network"`, `"kernel"`, `"container"`, `"agent"` or `"other"`. Incidents group findings by domain. |
| `raise_after` | integer, at least 1 | `3` | Consecutive rounds the condition must hold before the finding is raised. |
| `clear_after` | integer, at least 1 | `3` | Consecutive quiet rounds before the finding is cleared, and before a lower severity replaces a higher one. |

Hysteresis counts rounds, not seconds. At the default interval, `raise_after = 3` means thirty seconds. A rise in severity is reported at once.

A rule that is invalid stops the agent from starting, and the message names the rule:

```text
error: threshold rule "custom.broken" is invalid: neither a warning nor a critical threshold is set
```

### Threshold rules

A threshold rule compares the latest value with a limit.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `comparison` | string | required | `"above"` breaches when the value is greater than the limit. `"below"` breaches when it is smaller. |
| `warning` | number | none | The warning limit. |
| `critical` | number | none | The critical limit. |
| `signal` | string | `"latest"` | `"latest"` compares the newest value. `"delta"` compares the change since the previous round, which suits counters such as `vm.oom_kills_total`. A delta finding says `rose by 1 (above 0)`, and its evidence holds the change as `value` and the counter itself as `latest`. `"onset"` raises only when a reading is in a worse band than the previous one, and then lasts while the newest reading stays beyond the limit, which suits a flag such as `fs.read_only`. `"ewma"` compares an exponentially weighted moving average of the points of the window, and `"quantile"` compares a quantile of those points. Both suit a level that should be high for a while, not for one round. |
| `half_life` | duration | none | Required for `signal = "ewma"` and refused for every other signal. The time after which a point counts half as much as the newest one. The weight depends on the time between points, so a gap or an uneven interval needs no special case. Between `"1ms"` and one year. |
| `quantile` | number | none | Required for `signal = "quantile"` and refused for every other signal. Above 0 and below 1, for example `0.95`. The value is the point at rank `floor(quantile * (n - 1))` of the sorted points of the window, which is exact because the window is bounded by `store.capacity_per_series`. |
| `window` | duration | none | Required for `signal = "quantile"`, optional for `signal = "ewma"` (the default is four half-lives, so the first point of the window weighs at most 6.25%), refused for the other signals. How far back from the newest point the statistic reads, inside the uninterrupted run of the series. For `"ewma"` it must not be shorter than `half_life`. |

A statistic is computed only over a window that the history covers. When the points do not reach back the whole `window`, when the series was interrupted inside it, or, for a quantile, when there are fewer points than `ceil(1 / min(quantile, 1 - quantile))` (at least 3, so the quantile is not simply the maximum), the round counts as `insufficient` in the observer outcomes and no value, finding or evidence is produced. A series that stopped reporting counts as `unavailable`. The default ring holds 360 points, one hour at the default interval, so a window longer than that, or a quantile above 0.997, never has enough history and stays `insufficient`. A finding says what it computed, for example `has a moving average of 99 over 2m (half-life 1m) (above 97)` or `has a quantile of 95 over 1h (quantile 0.95) (above 90)`, and its evidence holds `value`, `latest` (the newest point), `threshold`, `window_seconds`, `points` and either `half_life_seconds` or `quantile`.

A key that does not belong to the signal is refused when the file is loaded, and the error lists the valid signals:

```text
the key `half_life` does not apply to signal = "latest", it belongs to signal = ewma; the valid signals are latest, delta, onset, ewma, quantile
```

```toml
[[observers.threshold.rules]]
id = "custom.memory_stays_high"
description = "Memory use stayed high"
metric = "mem.used_percent"
domain = "memory"
comparison = "above"
warning = 90.0
signal = "ewma"
half_life = "5m"
window = "20m"
```

Set `warning`, `critical` or both. With both, they must be ordered for the comparison: for `"above"`, `warning` is not above `critical`, and for `"below"`, `warning` is not below `critical`.

```toml
[[observers.threshold.rules]]
id = "custom.data_volume_full"
description = "The data volume is nearly full"
metric = "fs.used_percent"
labels = { mount = "/var/lib/data" }
domain = "storage"
comparison = "above"
warning = 80.0
critical = 92.0
raise_after = 2
clear_after = 5
```

Use `"below"` to watch for a value that drops. `net.link_up` is 1 when an interface is up.

```toml
[[observers.threshold.rules]]
id = "custom.uplink_down"
description = "The uplink interface is down"
metric = "net.link_up"
labels = { interface = "eth0" }
domain = "network"
comparison = "below"
critical = 1.0
raise_after = 2
clear_after = 2
```

An `"onset"` rule suits a state that is part of how a host is set up when the agent first sees it, and that is a failure only when it appears later. A reading is an onset when its severity is higher than the severity of the previous reading. A series that is beyond a limit from its first reading raises nothing, and neither does one that comes back beyond it after a gap. Once raised, the finding lasts, and can escalate, while the newest reading stays beyond the limit, and it clears after `clear_after` rounds back within limits. A crossing happens in one round, so `raise_after` must be 1, and any other value is an invalid rule.

```toml
[[observers.threshold.rules]]
id = "custom.uplink_dropped"
description = "The uplink interface went down"
metric = "net.link_up"
labels = { interface = "eth0" }
domain = "network"
comparison = "below"
critical = 1.0
signal = "onset"
raise_after = 1
clear_after = 2
```

The default rule `storage.read_only` is an onset rule, because the root of a container run with `--read-only` is read-only from the start, and so is `/etc/hostname`, which Docker mounts into it. To get back the level-based rule of `0.1.0-alpha.2`, in which every read-only filesystem raises a warning, replace the default by its id with a rule that leaves `signal` at `"latest"` ([Replacing a default rule](#replacing-a-default-rule)).

### Forecast rules

A forecast rule fits a trend through the points of a series and estimates when the series reaches `limit`. It raises a finding when that time is within the horizon. The trend is a line fitted by least squares unless the rule asks for the `robust` or the `damped` estimator, see [Exhaustion forecasts](observers.md#exhaustion-forecasts). The points are the newest `window` raw points of the store unless the rule asks for `history = "tiered"`, which reads the last `lookback` from the [retention tiers](#storetiers).

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `limit` | number | `0.0` | The value the series is heading for. Always set it. |
| `window` | integer | `120` | Points used for the fit. At least `min_points`. |
| `min_points` | integer, at least 3 | `30` | Fewer points than this and the rule stays quiet. |
| `min_r_squared` | number, 0 to 1 | `0.8` | How well the line must fit. A noisy series with a weak trend stays quiet. Used by `least_squares` only. |
| `min_span` | duration | `"0s"` | Time from the oldest to the newest point of the window that the rule needs before it forecasts. A shorter history counts as insufficient, like too few points. `"0s"` asks for nothing beyond `min_points`. |
| `estimator` | string | `"least_squares"` | `"least_squares"` is the line of every earlier release. `"robust"` fits the median of the slopes between all pairs of points, ignores bursts, and adds a range of earliest and latest time that is labeled uncalibrated. `"damped"` fits a trend that slows down, with the same range, and stays quiet when the series levels off short of the limit. |
| `history` | string | `"raw"` | `"raw"` reads the newest `window` raw points. `"tiered"` reads the last `lookback` from the finest retention tier that covers it, and the raw points when the raw ring has not dropped a point yet, when the tiers are suspended or when the metric has no tier. `window` has no effect when `history` is `"tiered"`. |
| `lookback` | duration | `"6h"` | How much history a `"tiered"` rule reads. Above 0 and at most `"30d"`. A finding that was judged on a tier has `resolution_seconds` in its evidence. |
| `warning_within` | duration | `"24h"` | Warning when the limit is expected within this time. |
| `critical_within` | duration, above 0 | `"1h"` | Critical when the limit is expected within this time. Not above `warning_within`. |

```toml
[[observers.forecast.rules]]
id = "custom.data_volume_forecast"
description = "The data volume is filling up"
metric = "fs.avail_bytes"
labels = { mount = "/var/lib/data" }
domain = "storage"
limit = 0.0
window = 180
min_points = 60
min_r_squared = 0.9
warning_within = "12h"
critical_within = "2h"
```

With `estimator = "robust"`, a window as long as the store keeps is the useful choice. At the default store of 360 points and a 10 second interval that is one hour, and `min_span` makes the rule wait for it.

```toml
[[observers.forecast.rules]]
id = "custom.data_volume_robust_forecast"
description = "The data volume is filling up"
metric = "fs.avail_bytes"
labels = { mount = "/var/lib/data" }
domain = "storage"
limit = 0.0
estimator = "robust"
window = 360
min_points = 60
min_span = "30m"
warning_within = "12h"
critical_within = "2h"
```

The robust estimator needs a slope that its 80% range keeps away from zero, so `min_r_squared` has no effect on it. A raised finding has `earliest_seconds` and `latest_seconds` in its evidence, and its summary ends with `(range 1h 20m to 2h 5m, uncalibrated)`. No probability is shown.

A tiered rule is the way to forecast over more than the store holds in raw points. The tiers keep the metrics of `store.tiers.metrics`, one minute means for 24 hours and ten minute means for 7 days, so a rule on another metric reads its raw points whatever it asks for.

```toml
[[observers.forecast.rules]]
id = "custom.data_volume_tiered_forecast"
description = "The data volume is filling up"
metric = "fs.avail_bytes"
labels = { mount = "/var/lib/data" }
domain = "storage"
limit = 0.0
estimator = "robust"
history = "tiered"
lookback = "12h"
min_points = 60
min_span = "2h"
warning_within = "24h"
critical_within = "4h"
```

The default forecast rules do not use it. Whether they should is decided on a recording that holds a real exhaustion, and the 27 hour recording of a real server held none, see [the forecast backtest](evaluation.md#forecast-backtest).

### Anomaly rules

An anomaly rule compares the newest value with the median of the previous `window` points, measured in robust deviations (the median absolute deviation, scaled). A few outliers in the history do not hide the next one.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `window` | integer | `60` | Points of history behind the baseline. At least `min_points`. |
| `min_points` | integer, at least 3 | `30` | Less history than this and the rule stays quiet. |
| `warning_z` | number, above 0 | `6.0` | Deviations for a warning. |
| `critical_z` | number, above 0 | `12.0` | Deviations for a critical finding. Not below `warning_z`. |
| `direction` | string | `"up"` | `"up"`, `"down"` or `"both"`: which side of the baseline counts. |
| `min_scale` | number, above 0 | `1.0` | The smallest deviation worth measuring, in the metric's own unit. A flat series would otherwise turn noise into an alarm. |

```toml
[[observers.anomaly.rules]]
id = "custom.context_switch_spike"
description = "Context switches jumped far above normal"
metric = "cpu.context_switches_per_second"
domain = "cpu"
window = 90
min_points = 45
warning_z = 8.0
critical_z = 16.0
direction = "up"
min_scale = 1000.0
```

### Shift rules

A shift rule finds a level that has moved and stayed moved, using a CUSUM. It takes the median of the `baseline` older points, then sums how far each of the `recent` newest points is from it, less `drift`, never going below zero. It needs `baseline + recent` points of history, so that sum cannot exceed `store.capacity_per_series`. There are no default shift rules.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `baseline` | integer, at least 10 | `60` | Older points that define the normal level. |
| `recent` | integer, at least 2 | `12` | Newest points that are tested against it. |
| `drift` | number, at least 0 | `0.5` | Deviation tolerated at every step before it counts. |
| `warning_h` | number, above 0 | `8.0` | Sum for a warning. |
| `critical_h` | number, above 0 | `16.0` | Sum for a critical finding. Not below `warning_h`. |
| `direction` | string | `"up"` | `"up"`, `"down"` or `"both"`. |
| `min_scale` | number, above 0 | `1.0` | As for anomaly rules. |

```toml
[[observers.shift.rules]]
id = "custom.load_shift"
description = "The load per core moved to a new level"
metric = "load.per_core_1m"
domain = "cpu"
baseline = 120
recent = 18
drift = 0.5
warning_h = 8.0
critical_h = 16.0
direction = "up"
min_scale = 0.25
```

The values in these examples show the shape of each rule. They are not tuned recommendations: tune limits against your own hosts.

Every rule evaluates a series while its newest point is no older than one and a half intervals, so a series that misses one round is evaluated again on its newest point. Past that bound the series is unavailable, and its finding is held, neither raised nor cleared.

### Watching a model score

A loaded model publishes its score as the series `model.score`, labeled with the model's id, once every feature of the model has a full window of points. The model's own thresholds already raise findings from the score. A rule on `model.score` is an extra view of it, for example one that reacts only to a score that stays high:

```toml
[[observers.threshold.rules]]
id = "custom.nano_memory_score_high"
description = "The memory model score stayed high"
metric = "model.score"
labels = { model = "nano-memory" }
domain = "memory"
comparison = "above"
warning = 0.8
raise_after = 6
clear_after = 6
```

The rule stays quiet when no model with that id is loaded. The `model.score` series is described in [observers.md](observers.md#the-modelscore-series).

### Disabling default rules

Drop individual default rules by id with `disable`. The ids are in [Default rules](#default-rules).

```toml
[observers.threshold]
disable = ["cpu.iowait", "cpu.steal"]
```

Switch off a whole detector, or keep a detector but only with your own rules:

```toml
[observers.anomaly]
enabled = false

[observers.forecast]
defaults = false
```

### Replacing a default rule

A custom rule with the id of a default replaces the default whole. Keys you leave out take the rule defaults of the tables above, not the values of the rule you replace, so repeat its `labels` and its `raise_after` and `clear_after` when they matter.

```toml
[[observers.threshold.rules]]
id = "memory.high_usage"
description = "Memory usage is high"
metric = "mem.used_percent"
domain = "memory"
comparison = "above"
warning = 80.0
critical = 95.0
```

Two custom rules of the same detector with the same id are an error.

## Default rules

The agent starts with 47 rules: 39 threshold rules, 4 forecast rules and 4 anomaly rules. The tables are taken from `crates/observers/src/defaults.rs`. Limits are in the unit of the metric. `Notes` shows labels, `increase per round` for rules that watch the change since the last round, `at onset` for rules that raise only when a reading moves into a worse band than the previous one, and the hysteresis when it is not the default of 3 and 3.

`crates/agent/tests/catalog.rs` fails when a default rule watches a metric that no collector and no agent vital produces, so these names stay valid.

### Default threshold rules

| Rule id | Metric | Domain | Warning | Critical | Notes |
| --- | --- | --- | --- | --- | --- |
| `memory.high_usage` | `mem.used_percent` | memory | 90 | 97 |  |
| `memory.swap_usage` | `swap.used_percent` | memory | 50 | 80 |  |
| `memory.oom_kill` | `vm.oom_kills_total` | memory | none | 0 | increase per round; raise 1, clear 6 |
| `memory.reclaim_stalls` | `vm.reclaim_stalls_per_second` | memory | 5 | 50 |  |
| `memory.pressure` | `pressure.some_avg10` | memory | 10 | 40 | labels `resource=memory` |
| `memory.pressure_full` | `pressure.full_avg10` | memory | 5 | 20 | labels `resource=memory` |
| `cpu.pressure` | `pressure.some_stall_percent` | cpu | 50 | 80 | labels `resource=cpu`; raise 6, clear 3 |
| `cpu.load` | `load.per_core_1m` | cpu | 2 | 4 | raise 6, clear 3 |
| `cpu.steal` | `cpu.steal_percent` | cpu | 10 | 25 | raise 6, clear 3 |
| `cpu.iowait` | `cpu.iowait_percent` | cpu | 30 | 60 | raise 6, clear 3 |
| `storage.filesystem_full` | `fs.used_percent` | storage | 85 | 95 |  |
| `storage.inodes_full` | `fs.inodes_used_percent` | storage | 85 | 95 |  |
| `storage.read_only` | `fs.read_only` | storage | 0 | none | at onset; raise 1, clear 3 |
| `storage.disk_busy` | `disk.busy_percent` | storage | 90 | 99 | raise 6, clear 3 |
| `storage.read_latency` | `disk.read_latency_seconds` | storage | 0.1 | 0.5 |  |
| `storage.write_latency` | `disk.write_latency_seconds` | storage | 0.1 | 0.5 |  |
| `storage.pressure` | `pressure.some_avg10` | storage | 20 | 60 | labels `resource=io` |
| `network.tcp_retransmits` | `net.tcp_retransmit_percent` | network | 2 | 10 |  |
| `network.receive_errors` | `net.rx_errors_per_second` | network | 1 | 100 |  |
| `network.transmit_errors` | `net.tx_errors_per_second` | network | 1 | 100 |  |
| `network.receive_drops` | `net.rx_dropped_per_second` | network | 10 | 1000 |  |
| `network.transmit_drops` | `net.tx_dropped_per_second` | network | 10 | 1000 |  |
| `kernel.file_handles` | `kernel.file_handles_percent` | kernel | 80 | 95 |  |
| `kernel.conntrack` | `kernel.conntrack_percent` | kernel | 80 | 95 |  |
| `kernel.tasks` | `kernel.tasks_percent` | kernel | 80 | 95 |  |
| `container.memory_near_limit` | `cgroup.memory_used_percent` | container | 85 | 95 |  |
| `container.oom_kill` | `cgroup.memory_oom_kills_total` | container | none | 0 | increase per round; raise 1, clear 6 |
| `container.cpu_throttled` | `cgroup.cpu_throttled_percent` | container | 25 | 60 | raise 6, clear 3 |
| `container.pids_near_limit` | `cgroup.pids_used_percent` | container | 80 | 95 |  |
| `container.memory_pressure` | `cgroup.pressure_some_avg10` | container | 10 | 40 | labels `resource=memory` |
| `agent.memory` | `agent.memory_rss_bytes` | agent | 150 MiB | 250 MiB |  |
| `agent.cpu` | `agent.cpu_percent` | agent | 5 | 25 | raise 6, clear 3 |
| `agent.slow_rounds` | `agent.tick_duration_seconds` | agent | 2 | 5 |  |
| `agent.collector_errors` | `agent.collector_errors` | agent | 0 | none |  |
| `agent.dropped_samples` | `agent.samples_rejected_total` | agent | 0 | none | increase per round; raise 2, clear 6 |
| `agent.sink_errors` | `agent.sink_errors_total` | agent | 0 | none | increase per round; raise 1, clear 3 |
| `agent.observer_faults` | `agent.observer_faults_total` | agent | 0 | none | increase per round; raise 1, clear 6 |
| `agent.observers_disabled` | `agent.observers_disabled` | agent | 0 | none | raise 1, clear 1 |
| `agent.models_rejected` | `agent.models_rejected` | agent | 0 | none | raise 1, clear 1 |

`cpu.pressure` reads the share of the interval in which tasks were stalled, because the [first measurement](evaluation.md#first-measurement) showed the kernel's ten second average to be slow to rise. The other pressure rules still read the kernel's average and have not been measured.

### Default forecast rules

| Rule id | Metric | Domain | Limit | Warning within | Critical within |
| --- | --- | --- | --- | --- | --- |
| `storage.filesystem_forecast` | `fs.avail_bytes` | storage | 0 | 24h | 4h |
| `storage.inodes_forecast` | `fs.inodes_used_percent` | storage | 100 | 24h | 4h |
| `memory.exhaustion_forecast` | `mem.available_bytes` | memory | 0 | 1h | 15m |
| `container.memory_forecast` | `cgroup.memory_used_percent` | container | 100 | 1h | 15m |

The default forecast rules set their own values and do not use the defaults of a custom rule: a `window` of 180 points, `min_points` of 60, `min_r_squared` of 0.9, and `raise_after` and `clear_after` of 6. At the default interval of 10 seconds a rule needs ten minutes of readings after every start before it can forecast.

### Default anomaly rules

| Rule id | Metric | Domain | `min_scale` |
| --- | --- | --- | --- |
| `storage.read_latency_anomaly` | `disk.read_latency_seconds` | storage | 0.005 |
| `storage.write_latency_anomaly` | `disk.write_latency_seconds` | storage | 0.005 |
| `network.retransmit_anomaly` | `net.tcp_retransmit_percent` | network | 0.5 |
| `cpu.load_anomaly` | `load.per_core_1m` | cpu | 0.25 |

The default anomaly rules keep a `window` of 60 points, a `min_points` of 30 and the direction `"up"`, and set `warning_z` to 8, `critical_z` to 16, and `raise_after` and `clear_after` to 3. The defaults of a custom rule are 6 and 12.

## Observing a node from a container

A container sees its own namespaces. To observe the node it runs on, give it the node's `/proc` view, `/sys` and root filesystem, and point `paths` at them.

```toml
[paths]
root = "/host"
proc = "/proc"
sys = "/host/sys"

[collectors.filesystem]
mounts_file = "1/mounts"
```

What each line stands for:

- `proc = "/proc"` stays as it is. With `hostPID: true` (`--pid=host` in Docker), the container's `/proc` lists the node's processes, and its system-wide files such as `meminfo`, `stat` and `loadavg` describe the node. With `hostNetwork: true` (`--network=host`), `/proc/net` is the node's.
- `sys = "/host/sys"` is the node's `/sys`, mounted read-only. It gives the block devices, the interface state, the node's cgroup hierarchy and the DMI files that environment detection reads.
- `root = "/host"` is the node's `/`, mounted read-only. The filesystem collector calls `statvfs` on each mount point of the node below this prefix.
- `mounts_file = "1/mounts"` lists the mounts of process 1. The default `self/mounts` lists the container's own mounts. With `hostPID`, process 1 is the node's init.

The two mounts are read-only, and the agent never writes to them. They still let anything that runs in the container read the node's files, which is a deliberate exposure. [deployment.md](deployment.md#security-trade-offs-of-host-mounts) lists it, and the example DaemonSet in `deploy/kubernetes/daemonset.yaml` applies this recipe with the configuration in `deploy/kubernetes/sysora.toml`.

Without these settings and mounts the agent still runs, but it describes the container and not the node. [What a container cannot see](deployment.md#what-a-container-cannot-see) lists the differences.

## Checking a configuration

```console
$ sysora config check --config sysora.toml
configuration is valid (sysora.toml)
$ sysora config show --config sysora.toml
```

`sysora config schema` prints the JSON Schema of the file. It is generated from the Rust types by the `sysora-schema` crate, committed at [`crates/schema/schema/sysora-config.schema.json`](../crates/schema/schema/sysora-config.schema.json) and embedded in the binary, so it needs no configuration file and no network. A test fails when the committed file differs from what the types generate. The schema gives an editor the keys, the types, the enumerations, the defaults and the refusal of unknown keys, and it does not carry the ranges and cross checks that `config check` makes. Taplo (the TOML language server) uses it for files named `sysora.toml` through the `.taplo.toml` of the repository, and for any other editor a first line `#:schema <url or path>` does the same. Both `deploy/config/sysora.toml` and `deploy/kubernetes/sysora.toml` were checked against it with a general JSON Schema validator on 2026-12-18, and a misspelled key was rejected.

`sysora doctor` runs the same validation, and also reports the collectors, the model pack and the status path of the host it runs on. Its first line says where the configuration came from: a loaded file is a pass that names the path, and the built-in defaults are information that points to `sysora init`.

## The Hub file

The Hub reads `hub.toml`, a strict file of its own: an unknown key is an error and every key has a default. The base keys, including the operator listener, are in [the Hub](hub.md#the-hub-side). Two optional tables turn on outbound paths of the Hub. Both are off until they are written, both are checked when the Hub starts, secrets included, and a Hub built without the matching cargo feature (`notify` or `otel`) refuses the table with a message that names the feature instead of ignoring it.

A URL that carries a secret, a token and a routing key are never written in the file. They are references: `env:NAME`, `file:/absolute/path` or `credential:name` (a systemd credential). They are resolved when the Hub starts, which fails when one does not resolve, and again for every delivery, so a rotated file works without a restart. The `allow` list of a destination holds egress rules: a host name, a `*.suffix`, an address or a CIDR range, each with an optional port. The check is default deny and always allows the local machine. It compares the host in the URL with the rules and does not resolve the name, so list only names you control. See [security](security.md#the-hub).

The [Console](console.md) and the SDKs read no configuration file. `sysora hub console` is set by flags only (`--listen`, `--max-connections`, `--max-per-address`, `--max-upstream`, `--request-timeout`, `--upstream-timeout`, `--hosts-per-page` and `--incidents-per-page`, each with a default and a hard ceiling that the [Console guide](console.md#limits) lists), plus the connection flags of the other `hub` commands. A client of an SDK sets its limits in code.

### `[notify]`

Notification channels for incidents. The behavior is in [the Hub](hub.md#notifications) and the crate README is [`crates/notify`](../crates/notify/README.md).

```toml
[notify]
queue = 256

[[notify.channels]]
name = "ops-chat"
kind = "slack"
url_ref = "credential:slack-webhook"
allow = ["hooks.slack.com"]
min_severity = "warning"
tenants = ["acme"]
```

| Key | Type | Default | Meaning and limit |
| --- | --- | --- | --- |
| `queue` | integer, 1 to 10000 | `256` | Events a channel holds before it refuses new ones. |
| `channels` | list of tables | none | At most 16, names unique. |
| `name` | string | required | 1 to 32 characters: lower case letters, digits, dash and underscore, starting with a letter or digit. |
| `kind` | string | required | `webhook`, `slack`, `teams` or `pagerduty`. |
| `url` | string | none | The destination, at most 2048 bytes, `https://` or `http://` to the local machine, no user name, query or fragment. Exactly one of `url` and `url_ref`. Refused for `slack` and `teams`. |
| `url_ref` | secret reference | none | The same, read from a secret. Required for `slack` and `teams`, whose webhook URL is a credential. |
| `token_ref` | secret reference | none | A bearer token, for `webhook` only. |
| `routing_key_ref` | secret reference | none | The PagerDuty routing key. Required for `pagerduty` and refused for the other kinds. |
| `allow` | list of strings | required | 1 to 32 egress rules. The destination must match one. |
| `min_severity` | string | `"warning"` | `info`, `warning` or `critical`. |
| `tenants` | list of strings | all | At most 64 tenant names. |
| `rate_per_minute` | integer, 1 to 600 | `30` | Events admitted in any sliding 60 seconds. |
| `retries` | integer, 0 to 5 | `3` | Attempts after the first, for a connection failure, a timeout, a 429 and a 5xx. |
| `retry_backoff` | duration, 10ms to 30s | `"1s"` | Doubled per attempt, capped at 60s, jittered, and `Retry-After` is honored up to 60s. |
| `timeout` | duration, 1s to 60s | `"10s"` | The whole request, reply included. |
| `dry_run` | boolean | `false` | Render and count, send nothing. |

A redirect is never followed and a reply of more than 16 KiB is a failure. The tracker of announced incidents holds at most 10,000 and lives in memory.

### `[otel]`

OpenTelemetry export over OTLP/HTTP with JSON. The behavior is in [the Hub](hub.md#opentelemetry-export) and the crate README is [`crates/otel`](../crates/otel/README.md).

```toml
[otel]
endpoint = "https://collector.example.com:4318"
allow = ["collector.example.com"]
token_ref = "credential:otlp-token"
resource = { "deployment.environment" = "prod" }
```

| Key | Type | Default | Meaning and limit |
| --- | --- | --- | --- |
| `endpoint` | string | required | `https://`, or `http://` to the local machine, at most 2048 bytes, no user name, query or fragment. Logs go to `<endpoint>/v1/logs` and metrics to `<endpoint>/v1/metrics`. |
| `allow` | list of strings | required | 1 to 32 egress rules. The endpoint must match one. |
| `token_ref` | secret reference | none | Sent as a bearer token, or as the value of `token_header`. |
| `token_header` | string | none | A lower case header name, for example `x-api-key`. Needs `token_ref`. |
| `service_name` | string | `"sysora-hub"` | 1 to 64 letters, digits, dots, dashes and underscores. |
| `resource` | table of strings | none | At most 16 attributes with lower case dotted keys and values of 1 to 128 characters, never `service.name`. |
| `queue` | integer, 1 to 100000 | `2048` | Items held. When it is full the **oldest** is dropped and counted. |
| `batch` | integer, 1 to 1000 | `200` | Items per request, not above `queue`. |
| `flush_interval` | duration, 500ms to 60s | `"5s"` | The longest an item waits for a batch to fill. |
| `timeout` | duration, 1s to 60s | `"10s"` | The whole request, reply included. |
| `retries` | integer, 0 to 5 | `3` | Attempts after the first, with `retry_backoff` as above. |
| `retry_backoff` | duration, 10ms to 30s | `"1s"` | Doubled per attempt and capped at 60s. |
| `signals` | list of strings | all three | `findings`, `incidents` and `metrics`, each at most once and at least one. |
| `dry_run` | boolean | `false` | Render and count, send nothing. |

Text is redacted and cut at 2048 characters before it is encoded, a redirect is never followed, a reply is read up to 64 KiB, and an OTLP `partialSuccess` is counted as rejected.

## The providers file

Model providers and agent roles are not in `sysora.toml`. They are in `providers.toml`, which only builds with the `intelligence` feature of `sysora-cli` read and the host agent never reads. The reasons and the rules are in [ADR 0031](adr/0031-providers-and-credential-references.md), and the commands that edit it are in [cli.md](cli.md#model-providers).

- `sysora --providers <PATH>` or `SYSORA_PROVIDERS` names the file. Without either, the first that exists of `$XDG_CONFIG_HOME/sysora/providers.toml` (or `~/.config/sysora/providers.toml`) and `/etc/sysora/providers.toml` is used. Root never reads the user file. An explicit path that cannot be read is an error.
- The file is strict TOML. An unknown key or table is an error that names it. The file is checked as a whole when it is loaded, and a literal credential is refused before anything else is parsed.
- A missing file is an empty one: no provider and no role.

```toml
[providers.local]
kind = "gguf"
class = "local"
model = "qwen-small"
binary = "/usr/local/bin/llama-server"
model_file = "/var/lib/sysora/models/qwen-small.gguf"
model_sha256 = "<64 hexadecimal digits>"

[providers.cloud]
kind = "openai"
class = "external"
model = "model-name"
endpoint = "https://api.example.com/v1"
api_key = "env:EXAMPLE_API_KEY"

[providers.cloud.capabilities]
context_window = 128000

[agents.diagnosis]
provider = "local"
max_output_tokens = 512
```

### `[providers.NAME]`

`NAME` is a lowercase letter or digit followed by up to 47 lowercase letters, digits, dashes or underscores.

| Key | Default | Applies to | Meaning |
| --- | --- | --- | --- |
| `kind` | required | all | `openai`, `ollama`, `anthropic`, `bedrock` or `gguf` |
| `class` | required, no default | all | `local`, `private` or `external`: where the data goes |
| `model` | required | all | The model name, or the alias of the GGUF model |
| `endpoint` | `http://127.0.0.1:11434` for `ollama` | `openai` (required), `ollama`, `anthropic` | The base URL. A credential is not sent over `http://` to a host that is not a loopback address |
| `api_key` | none | `openai` (optional), `anthropic` (required) | A credential reference |
| `region`, `access_key_id`, `secret_access_key`, `session_token` | `region`, `access_key_id` and `secret_access_key` are required; `session_token` is optional | `bedrock` | The AWS region and credential references |
| `token_field` | `openai`'s default | `openai` | `max_tokens` or `max_completion_tokens` |
| `num_ctx` | none | `ollama` | The context size that is asked of the server |
| `binary`, `model_file`, `model_sha256` | required, required, computed by `sysora config provider add` | `gguf` | The `llama-server` binary, the GGUF file and its pinned SHA-256 |
| `threads`, `startup_timeout_seconds` | none, 120 | `gguf` | Threads of the server and the wait for it to be ready |
| `max_sensitivity` | the ceiling of the class | all | `aggregate`, `identifying` or `restricted`. It can lower the ceiling and never raise it. `secret` is never sent |
| `timeout_seconds` | 60 | all | The call timeout, above zero and at most ten minutes |
| `max_concurrent` | 2 | all | Calls in flight to this provider. One more fails as busy |
| `max_response_bytes` | 4 MiB | all | The cap on a reply |
| `retry_attempts` | the policy default | all | Attempts, with a wait of 500 ms that doubles up to 8 s |

`[providers.NAME.capabilities]` declares what the provider cannot report itself: `context_window` (required for `openai`, `anthropic` and `bedrock`), `max_output_tokens`, `tool_calling`, `streaming`, `structured_output` and `vision`. A declared value is shown as declared, and a discovered one is shown as discovered. What is in neither is unknown and is never assumed.

A key that does not apply to the `kind` is an error, and so is a required key that is missing. A credential key whose value is not a reference is an error that names the key and says `env:NAME`, `file:/path` or `credential:NAME`, and the error does not contain the value.

### `[agents.ROLE]`

| Key | Default | Meaning |
| --- | --- | --- |
| `provider` | required | The provider that serves the role |
| `model` | the model of the provider | A model that replaces it |
| `max_input_tokens`, `max_output_tokens` | none | Budgets of one request. A request over the input budget is not sent, and the output budget is always sent to the provider |
| `session_tokens` | none | Tokens the role may use in one session |
| `fallbacks` | empty | Providers to try, in order, when a call fails for a reason that a fallback can fix. A fallback more external than the primary is refused, and a call that the egress gate refuses is not retried |

`sysora config check` validates the file with the rest of the configuration. Run `sysora provider test` to talk to the providers.

### The `reasoner` role

[`sysora reason`](cli.md#reason) uses the role named `reasoner`. It adds no key to either file: bind the role with `sysora config agent set reasoner --provider NAME`, or write `[agents.reasoner]` by hand, and every key of [`[agents.ROLE]`](#agentsrole) applies.

```toml
[agents.reasoner]
provider = "local"
max_input_tokens = 12000
max_output_tokens = 1500
session_tokens = 80000
```

- `max_input_tokens` and `max_output_tokens` are budgets of one request. The context that the Reasoner builds is at most `--context-tokens` (6,000 by default), and a request that would exceed `max_input_tokens` is not sent. `max_output_tokens` is always sent to the provider, and the Reasoner accepts at most 16 KiB of any reply whatever the provider returns.
- `session_tokens` is enforced by the gateway, and the session of the Reasoner has its own limit, `--max-tokens` (60,000 by default). Whichever is reached first ends the session, and the report says which.
- `fallbacks` work as for any role. The report counts the fallbacks that were used, and a fallback that is more external than the primary is refused as before.
- The model, the capabilities and the limits of the provider decide how the Reasoner talks to it. It asks the provider what it supports, uses native tool calls when they are supported, constrained JSON output when only that is, and JSON requested in the prompt when neither is, and the report names the mode. A capability that is unknown is not assumed.

The step, tool-call, wall-time and probe limits of the role are not keys of the file. They are options of `sysora reason`, so that a run states what it was allowed to spend. The case files that `sysora reason INCIDENT` finds are in [`investigation.cases_dir`](#investigation), and the log tail probe can read only the files of `investigation.log_files`, and only when `--allow-sensitive-probes` is given.

The operator policy that gates the tools is a separate file, `policy.toml` or the one given with `--policy`, and it must define two roles. The built-in policy that `sysora reason` uses without `--policy` is this, with `expires` set to 24 hours after the process starts. The dates below are an example, and a copy of this file needs dates in the future:

```toml
version = 1

[roles.reasoner]
ceiling = "read"
autonomy = "observe"
max_sensitivity = "identifying"

[roles.verifier]
ceiling = "read"
autonomy = "observe"
max_sensitivity = "identifying"

[[allow]]
id = "reasoner-case-read"
roles = ["reasoner"]
tool = "case.read"
expires = 2027-12-31T00:00:00Z
unlisted_arguments = "allow"

[[allow]]
id = "reasoner-probe-run"
roles = ["reasoner", "verifier"]
tool = "probe.run"
expires = 2027-12-31T00:00:00Z
unlisted_arguments = "allow"
```

The role `verifier` runs the falsifier probes that check an answer, so a policy that does not allow `probe.run` for it makes every answer that offers a falsifier inconclusive, never verified. A missing policy file denies everything, as for every role.

### The Coder role

`sysora fix` ([cli.md](cli.md#fix)) uses the role named `coder`. Nothing of the Coder is in `sysora.toml`: its limits, permissions and test settings are options of the command, and the provider comes from this file.

```toml
[providers.local]
kind = "ollama"
class = "local"
model = "model-name"

[providers.local.capabilities]
tool_calling = true
context_window = 32768

[agents.coder]
provider = "local"
max_output_tokens = 2048
```

- The provider has to declare `tool_calling = true`. The Coder has no other way to let a model act, so a provider that does not declare it, or that reports that it has no tool calling, is refused before anything is sent. `sysora config provider add` has no option for the capability, and the file is edited by hand.
- A `context_window`, declared or discovered, caps the context that the harness keeps for the session, after the room for the answer and the tool descriptions. Without one, the context is bounded by the size of the first message, which carries the incident, the candidate files and the base test results, plus a fixed slack.
- Source code and test output are labelled `restricted`. The default ceiling of the classes `local` and `private` is `restricted`, and the ceiling of `external` is `aggregate` and `max_sensitivity` can only lower it, so an `external` provider is refused by the egress gate with the reason `egress_refused`. This follows from the gate and the labels and has not been run against an external provider.
- The tool names of the Coder contain dots. They are sent to a provider with `__` in place of the dots and mapped back in the answer, because hosted APIs restrict the characters of a function name. This is tested against a local mock server and **not verified** against a real provider.
- A policy file given with `--policy` can define the role `coder`. Without one, the built-in policy allows the nine tools of the role, lets only `patch.apply` run without approval and denies everything else.

