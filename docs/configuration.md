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
unknown field `agnet`, expected one of `agent`, `paths`, `store`, `collectors`, `observers`, `models`, `sinks`, `status`, `recorder`, `logging`
```

- The agent validates the whole configuration before it starts: an interval under 1 second, a `store.stale_after` under three intervals, `store.max_series = 0`, a file sink with an empty path or a zero `max_bytes`, an empty status path while the status file is enabled, an empty recorder path or a zero recorder `max_bytes` while the recorder is on, a zero model budget while models are enabled, an unknown log level and any invalid observer rule are all refused.
- Durations are strings such as `"500ms"`, `"10s"`, `"1m 30s"` or `"2h"`. The units are `ns`, `us`, `ms`, `s`, `m`, `h`, `d` and `w`, the numbers are whole, and a bare number is rejected. The same form is used by `--wait` on the command line.
- A list that you set replaces the built-in list. This holds for `collectors.enabled`, for the filter lists of each collector, and for `sinks`. Rules are the exception: custom rules are added to the default rules, as described in [Writing custom rules](#writing-custom-rules).
- The file is read once, at start. Change it and restart the agent. Reloading on SIGHUP is Conceptual: the agent handles only SIGINT and SIGTERM, so SIGHUP ends it at once, like any signal without a handler, and the status file keeps `running` set to true. The systemd unit has no `ExecReload`.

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

## What the file does not control

The agent in v0.1 reads kernel interfaces and writes its own files. The one optional exception is [container names](#collectorscgroupnames), which sends a read request to the container runtime's socket. It runs no command, restarts no service and changes nothing on the host, so the file has no setting for privileges, autonomy or remediation. `agent.mode`, `[remediation]`, `[privacy]` and `[reasoner]` are refused as unknown keys, because nothing would act on them. There is no `sudo` switch, and the agent does not need a privileged user to do what it does today.

The design for acting on the host is a proposal that keeps permissions out of this file. [Security](security.md#executor-controls) describes a separate executor with minimum privileges and a policy that does not depend on any model. [ADR 0014](adr/0014-reasoning-separate-from-execution.md) starts the action catalog empty, and an action enters it only with a test, a review and a policy. [ADR 0018](adr/0018-operator-authority-in-a-policy-file.md) proposes where an operator would write that policy: a separate file that only root can write, with no `sudo` switch in it. None of this exists yet. The levels from L0 observe to L4 execute are defined in [Security](security.md#autonomy-levels), and the agent stays at L0 and L1.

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

At the defaults the points of all series take at most 360 × 4096 × 16 bytes, about 22.5 MiB, because a point is 16 bytes. That is an upper bound computed from the type, not a measurement of the agent's resident memory.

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

## `logging`

The agent's own logs go to stderr and never to stdout, where the records are.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `level` | string | `"info"` | One of `"error"`, `"warn"`, `"info"`, `"debug"`, `"trace"`. Anything else is refused. |
| `format` | string | `"text"` | `"text"` or `"json"`. |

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
| `signal` | string | `"latest"` | `"latest"` compares the newest value. `"delta"` compares the change since the previous round, which suits counters such as `vm.oom_kills_total`. A delta finding says `rose by 1 (above 0)`, and its evidence holds the change as `value` and the counter itself as `latest`. `"onset"` raises only when a reading is in a worse band than the previous one, and then lasts while the newest reading stays beyond the limit, which suits a flag such as `fs.read_only`. |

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

A forecast rule fits a straight line through the newest `window` points and estimates when the series reaches `limit`. It raises a finding when that time is within the horizon.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `limit` | number | `0.0` | The value the series is heading for. Always set it. |
| `window` | integer | `120` | Points used for the fit. At least `min_points`. |
| `min_points` | integer, at least 3 | `30` | Fewer points than this and the rule stays quiet. |
| `min_r_squared` | number, 0 to 1 | `0.8` | How well the line must fit. A noisy series with a weak trend stays quiet. |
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

`sysora doctor` runs the same validation, and also reports the collectors, the model pack and the status path of the host it runs on. Its first line says where the configuration came from: a loaded file is a pass that names the path, and the built-in defaults are information that points to `sysora init`.
