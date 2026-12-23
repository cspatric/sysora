# Deployment

The v0.1 agent runs as a systemd service on a host or VM, as a container, and as a Kubernetes DaemonSet that observes its node. All three run the same `sysora run` with the same configuration model. This page covers how to install, probe, size, upgrade and remove each of them.

> Status. The pre-release `v0.1.0-alpha.3` is published on GitHub, with a tarball for `x86_64-unknown-linux-musl` and one for `aarch64-unknown-linux-musl`, each with a SHA-256 file, and on `ghcr.io/cspatric/sysora` as a multi-architecture image. Nothing is signed: a SHA-256 file shows that a download is whole and not who published it, and the signing steps that the release workflow gained on 2026-12-18 have not run on a tag, see [Verifying a release](distribution.md#verifying-a-release). `crates/agent/tests/example_config.rs` checks that both example configurations parse and validate, and that the host example stays inside the directories the systemd unit creates. The amd64 image was run in Docker on one host with the command of [A container that watches itself](#a-container-that-watches-itself). The install of [Bare metal or VM with systemd](#bare-metal-or-vm-with-systemd), from an x86_64 tarball of `0.1.0-alpha.3` packed the way the release workflow packs it, ran in an Ubuntu 24.04 virtual machine: the service started, loaded the three models of the pack and passed `sysora doctor`, and the pack upgrade of [Upgrading](#upgrading) replaced the pack and kept the backup. Apart from that, the manifests and the container commands on this page have not been run. Treat what is marked **Verify** as unconfirmed.

| Where | Files | The agent sees |
| --- | --- | --- |
| A host or VM under systemd | `deploy/systemd/sysora.service`, `deploy/config/sysora.toml` | The host. |
| A container | `Dockerfile` | The container, or the host if you give it host mounts. |
| A Kubernetes node | `deploy/kubernetes/` | The node, through host mounts. |

The agent only reads the host. It writes its own status file and, if you configure them, record files. It opens no port, makes no network call and needs no capability. The reasons are in [ADR 0008](adr/0008-cloud-native-agent-contract.md). The one optional exception is [Container names](#container-names): when you turn them on, the agent sends a read request to the container runtime's Unix socket.

## Bare metal or VM with systemd

Install the binary, the unit, the example configuration and the model pack from a release. A release tarball `sysora-v<version>-<target>.tar.gz`, such as the two of `v0.1.0-alpha.3`, holds the binary, `LICENSE`, `README.md`, `sysora.service` and `sysora.toml` in one directory, for `x86_64-unknown-linux-musl` or `aarch64-unknown-linux-musl`. From `v0.1.0-alpha.3` the directory also holds the model pack `sysora-trained` in `share/sysora/models`: its `manifest.toml`, three weight files and its `NOTICE`. Download the tarball with the `.sha256` file next to it, check it and install the files:

```console
$ VERSION=0.1.0-alpha.3
$ NAME=sysora-v$VERSION-$(uname -m)-unknown-linux-musl
$ BASE=https://github.com/cspatric/sysora/releases/download/v$VERSION
$ curl -fsSL -O $BASE/$NAME.tar.gz -O $BASE/$NAME.tar.gz.sha256
$ sha256sum --check $NAME.tar.gz.sha256
$ tar -xzf $NAME.tar.gz
$ cd $NAME
$ sudo install -m 0755 sysora /usr/bin/sysora
$ sudo install -D -m 0644 sysora.toml /etc/sysora/sysora.toml
$ sudo sysora models install --config /etc/sysora/sysora.toml share/sysora/models
$ sudo install -m 0644 sysora.service /etc/systemd/system/sysora.service
$ sudo systemctl daemon-reload
$ sudo systemctl enable --now sysora
```

`sysora models install` checks the digest of every weight file, copies the pack to `models.dir`, `/usr/share/sysora/models` in the example configuration, and prints the models that load. It refuses a directory that already holds files, see [Upgrading](#upgrading). Skip that line to run with the statistical observers only.

`sha256sum --check` shows that the tarball is whole. It does not show who built it. `v0.1.0-alpha.3` and the releases before it are not signed, and the checksum file is on the same release page as the tarball, so it catches a damaged download and not a replaced one. [Verifying a release](distribution.md#verifying-a-release) lists the signature checks for the releases that carry signatures.

To build from source instead, install the files of the repository:

```console
$ cargo build --release --locked -p sysora-cli
$ sudo install -m 0755 target/release/sysora /usr/bin/sysora
$ sudo install -D -m 0644 deploy/config/sysora.toml /etc/sysora/sysora.toml
$ sudo sysora models install --config /etc/sysora/sysora.toml models/sysora-trained
$ sudo install -m 0644 deploy/systemd/sysora.service /etc/systemd/system/sysora.service
$ sudo systemctl daemon-reload
$ sudo systemctl enable --now sysora
```

The checksum detects a damaged download. Nothing is signed, so it does not show who published the file.

The unit runs `/usr/bin/sysora run --config /etc/sysora/sysora.toml`. Check it:

```console
$ systemctl status sysora
$ sysora doctor
$ sysora status
$ sysora health
```

`sysora doctor`, `status` and `health` read `/etc/sysora/sysora.toml` without an option, because it exists, so they look at the same status file as the service. When you run them as a regular user who has a file at `~/.config/sysora/sysora.toml`, that file is read first, so pass `--config /etc/sysora/sysora.toml` to look at the service.

The example configuration, `deploy/config/sysora.toml`, keeps the defaults for collectors and rules. It runs every 10 seconds, writes records to stdout and to a rotating file, `/var/log/sysora/records.jsonl` (32 MiB per file, 5 kept), and keeps the status file at `/run/sysora/status.json`. Under systemd, stdout and stderr go to the journal, so `journalctl -u sysora -o cat` shows records and logs together, and the file holds the records alone.

The unit is hardened:

| Setting | Effect |
| --- | --- |
| `DynamicUser=yes` | Runs as a transient unprivileged user. No account to create. |
| `RuntimeDirectory=sysora`, `LogsDirectory=sysora`, `StateDirectory=sysora` | Creates `/run/sysora` (status file), `/var/log/sysora` (file sink) and `/var/lib/sysora` for the user. The agent writes the first two, and `/var/lib/sysora` only when the recorder is on, because the default trace path is `/var/lib/sysora/trace.jsonl`. |
| `NoNewPrivileges=yes`, empty `CapabilityBoundingSet` and `AmbientCapabilities` | No privilege and no capability. |
| `ProtectSystem=strict`, `ProtectHome=yes`, `PrivateTmp=yes`, `PrivateDevices=yes` | The file system is read-only except the directories above. |
| `ProtectKernelTunables`, `ProtectKernelModules`, `ProtectKernelLogs`, `ProtectControlGroups`, `ProtectClock`, `ProtectHostname` | The kernel interfaces are read-only or hidden. |
| `RestrictAddressFamilies=AF_UNIX`, `IPAddressDeny=any` | No network. The agent makes no network call. `AF_UNIX` stays allowed, which the optional container name lookup needs. **Verify** it with this unit, see [Container names](#container-names). |
| `RestrictNamespaces`, `RestrictRealtime`, `RestrictSUIDSGID`, `LockPersonality`, `MemoryDenyWriteExecute` | Further restrictions on what the process may do. |
| `SystemCallFilter=@system-service` without `@privileged` and `@resources` | Only the calls an ordinary service needs. |
| `MemoryMax=256M`, `TasksMax=64` | Resource ceilings. See [Resource sizing](#resource-sizing). |
| `Restart=on-failure`, `RestartSec=5s`, `TimeoutStopSec=15s` | Restarts after a failure, and stops within 15 seconds. |

The unit does not use a systemd watchdog, so a hung agent is not restarted by systemd. Run `sysora health` from your monitoring if you need that.

`ExecStart` must name the native binary, not the npm launcher. The launcher is a Node process, and under `MemoryDenyWriteExecute=yes` Node stops at startup with a fatal V8 error (checked with Node 22.22.2 in a transient `systemd-run` unit that sets only that option). The release tarballs and the container image carry the binary without Node, and the platform package `@sysora/cli-linux-x64` or `@sysora/cli-linux-arm64` holds the same file.

## Files for the harness commands

A binary built with `--features harness` adds the [`audit`, `policy`, `action` and `session`](cli.md#audit-policy-action-and-session) commands. The release archives and packages do not have them, and the agent does not use them, so a normal deployment needs none of what follows. For a host that does, these are the permissions the code checks or assumes:

| Path | Owner and mode | Why |
| --- | --- | --- |
| `/etc/sysora/policy.toml` | owned by root, not writable by a group or by others, in a directory root owns | The loader refuses a file or a directory above it that fails this, and refuses a symbolic link in the path. A Kubernetes ConfigMap mount is made of symbolic links, so it is refused. `--allow-user-owned` accepts the current user as the owner, which gives up the separation from the agent. |
| `<state>/audit` | the user that runs the writer, created by `audit init` with mode 0750 | The chain refuses a directory that already exists and takes a lock, so a second writer is refused. The root key that `audit init` prints is not stored here and belongs somewhere the host cannot write. |
| `<state>/sessions` and `<state>/executor` | the user that runs the commands | Session logs, the nonce ledger and the executor records. The executor needs its own chain, made with `audit init --dir <state>/executor/audit`. |

None of this was tested as root or on a real cgroup file system.

## Without root access

To try the agent on a host where you cannot, or do not want to, install a service, run it as an ordinary user from your home directory. Nothing outside that directory changes, and the agent opens no port.

```console
$ mkdir -p ~/sysora/bin ~/sysora/data
$ install -m 0755 sysora ~/sysora/bin/sysora
```

Write `~/sysora/sysora.toml` with absolute paths, because the file does not expand `~`. From `0.1.0-alpha.2`, `sysora init --output ~/sysora/sysora.toml` can write the paths of the status file, the records and the trace for you, but it does not ask for the size limits of the files or for the model directory, so this file sets them by hand:

```toml
[agent]
interval = "10s"

[models]
enabled = true
dir = "/home/me/sysora/models"

[[sinks]]
kind = "file"
path = "/home/me/sysora/data/records.jsonl"
max_bytes = 8388608
keep = 3

[status]
path = "/home/me/sysora/data/status.json"

[recorder]
enabled = true
path = "/home/me/sysora/data/trace.jsonl"
max_bytes = 16777216
keep = 2
```

Put the model pack of the tarball where `models.dir` points, or leave the `[models]` section out to run with the statistical observers only:

```console
$ ~/sysora/bin/sysora --config ~/sysora/sysora.toml models install share/sysora/models
```

Start it at a low priority, detached from your session, with a ceiling on its address space, and ask it how it is doing:

```console
$ (ulimit -v 1048576; setsid -f nohup nice -n 10 ionice -c3 \
    ~/sysora/bin/sysora --config ~/sysora/sysora.toml run \
    > ~/sysora/data/agent.out 2> ~/sysora/data/agent.log < /dev/null)
$ ~/sysora/bin/sysora --config ~/sysora/sysora.toml doctor
$ ~/sysora/bin/sysora --config ~/sysora/sysora.toml status
```

To stop it, run `pkill -u "$USER" -x sysora`, and `rm -rf ~/sysora` removes everything it wrote.

`sysora agent start` is the shorter way to run the agent as the current user without a service manager. It starts `sysora run` in the background with the same configuration, keeps its output in `agent.log` in the state directory, and returns when the agent has reported its status. The state directory is `~/.local/state/sysora` unless `XDG_STATE_HOME` is set, so `rm -rf ~/sysora` does not remove the log. `sysora status` shows the agent, and `sysora stop` stops it. Both commands find the agent through the status file, so `[status] enabled` must be `true`, and `agent start` refuses to start when it cannot write that file. The built-in `status.path`, `/run/sysora/status.json`, is in a directory that a regular user cannot create, so keep the `[status]` section of the file above. `agent start` sets no priority and no limit, which the command above does. [`agent start`](cli.md#agent-start) and [`agent stop` and `stop`](cli.md#agent-stop-and-stop) have the details.

`agent start` is for trying the agent and for short runs: nothing starts the agent again after a crash, a logout or a reboot. To keep it running without root access, `sysora service install --config ~/sysora/sysora.toml` makes a systemd service of your user, with a restart after a failure and limits of 256M of memory and 64 tasks, and `--enable-linger` or `loginctl enable-linger` makes it start at boot. Its output goes to the journal of the user. [`service`](cli.md#service) has the details and what was checked.

Under systemd, use `systemctl` and not these commands. The unit sets `DynamicUser=yes` and `Restart=on-failure`, so the agent is a process of the service and of another user. A regular user cannot stop it with `sysora stop`, which refuses with `not allowed to stop process <pid>: it belongs to another user, run this command as that user or as root`. Use `sudo systemctl start sysora` and `sudo systemctl stop sysora`. **Verify.** `sysora agent start` and `sysora stop` were not run against the unit, and the refusal follows from the user of the unit and from the error that `kill` returns.

To watch containers, list their cgroups under `[collectors.cgroup]`. With Docker and the systemd cgroup driver, a container is the path `system.slice/docker-<id>.scope` below the cgroup root, and the `cgroup` label of its series is that path. A container gets a new identifier whenever it is recreated, so a path with the old one is reported as not found on every round. Use `system.slice/docker-*.scope` instead, which follows the containers that exist, see [Wildcards in cgroup paths](configuration.md#wildcards-in-cgroup-paths). By default the agent does not translate the identifier to a container name. [Container names](#container-names) turns that on, at the price of letting the agent's user open the Docker socket. The cgroup files are readable by any user, so measuring them needs no privilege.

What this gives up, compared with the unit above:

- None of the hardening. The agent runs with everything its user can do, and it only reads.
- No restart after a failure and no start at boot, unless you use [`sysora service install`](cli.md#service).
- No cgroup ceiling. The `ulimit` caps address space and not resident memory, and `nice` and `ionice` only lower its priority. The user service of [`sysora service install`](cli.md#service) sets `MemoryMax` and `TasksMax`.
- Only what your user can read. A mount that the kernel refuses to measure is reported as `denied` and not guessed.

It was run this way on one Ubuntu 24.04 virtual machine on AWS with two vCPUs and 3.7 GB of memory, next to six containers. It used 5.9 MiB of resident memory and about 50 milliseconds of CPU in its first three minutes, and `sysora doctor` passed every check. That is one machine and a few minutes, and it says nothing about a busy host.

## Containers with Docker

The `Dockerfile` builds a static musl binary and puts it in a distroless image that runs as user 65532. The image holds `/usr/local/bin/sysora`, the model pack `sysora-trained` in `/usr/share/sysora/models`, and a `/run/sysora` owned by that user. The build checks the digests of the pack with the binary it has just compiled, and fails when one does not match. The image contains no shell. Its entrypoint is `sysora` with the command `run`, so a bare `docker run` uses the built-in defaults. Its `HEALTHCHECK` runs `sysora health`.

The pre-release image is on `ghcr.io` for `linux/amd64` and `linux/arm64`. Pull it, or build one:

```console
$ docker pull ghcr.io/cspatric/sysora:0.1.0-alpha.3
$ make docker
```

`make docker` tags `ghcr.io/cspatric/sysora:dev`. `make docker TAG=<tag>` sets another tag, and `IMAGE=<name>` another name. Use `:dev` in the commands below to run your own build. The release workflow publishes `ghcr.io/cspatric/sysora` for `linux/amd64` and `linux/arm64` on a `v*` tag.

### A container that watches itself

```console
$ docker run -d --name sysora --restart unless-stopped \
    --read-only --tmpfs /run/sysora:size=16m,uid=65532,gid=65532 \
    --cap-drop ALL --security-opt no-new-privileges \
    ghcr.io/cspatric/sysora:0.1.0-alpha.3
```

The root filesystem is read-only. The agent's only write is the status file, in a small in-memory volume at `/run/sysora`. Records are on `docker logs sysora`, and so are the logs.

The agent reports `fs.read_only` as 1 for the root of this container and for `/etc/hostname`, which Docker mounts into it, and it raises no finding for them: `storage.read_only` fires when a filesystem turns read-only while the agent is watching it. `0.1.0-alpha.2` raised a warning and opened a storage incident for them within the first minute.

`uid=65532,gid=65532` gives the volume to the user of the image. Without those two options, on Docker 29.9.0 the agent could not write the status file there: it logged a warning, and the health check never passed. With them, the container was healthy 45 seconds after it started, and `sysora health` exited with 0.

This container describes itself: its own cgroup, its network namespace and the mounts it has. It is useful to try the agent. To describe a host, give it the host's view.

### A container that watches its host

Copy `deploy/kubernetes/sysora.toml` to `sysora.toml`. It sets the three paths and the mounts file for node observation, as explained in [Observing a node from a container](configuration.md#observing-a-node-from-a-container). Then:

```console
$ docker run -d --name sysora --restart unless-stopped \
    --read-only --tmpfs /run/sysora:size=16m,uid=65532,gid=65532 \
    --cap-drop ALL --security-opt no-new-privileges \
    --pid host --network host \
    -v /:/host:ro,rslave -v /sys:/host/sys:ro \
    -v "$PWD/sysora.toml:/etc/sysora/sysora.toml:ro" \
    ghcr.io/cspatric/sysora:0.1.0-alpha.3 run --config /etc/sysora/sysora.toml
```

- `--pid host` makes `/proc` list the node's processes, and makes `1/mounts` the node's mount table. `--network host` makes `/proc/net` the node's.
- The two read-only mounts give the agent the node's root and `/sys`. `rslave` lets mounts made on the node later appear in the container. It needs `/` on the node to be a shared mount, which systemd sets up by default. If Docker refuses the option, drop `,rslave` and restart the container after new filesystems are mounted on the node. **Verify** on your distribution.
- The configuration is mounted at `/etc/sysora/sysora.toml`, the default location, so the image's `HEALTHCHECK` finds it without an option.

Read-only bind mounts of `/` are a deliberate exposure. Read [Security trade-offs of host mounts](#security-trade-offs-of-host-mounts) first.

Look at it with `docker logs sysora`, `docker exec sysora /usr/local/bin/sysora doctor`, and `docker inspect --format '{{.State.Health.Status}}' sysora`.

### What a container cannot see

The agent describes what its namespaces and mounts show. Without the settings above:

| Missing | Effect |
| --- | --- |
| `--pid host` | `/proc/1/mounts` and `/proc/self/mounts` are the container's. The filesystem series describe the container's own mounts, mostly its overlay root. |
| `--network host` | `net.*` series describe the container's interfaces, such as `eth0`, and `net.tcp_*` describes the container's network namespace, not the node's. |
| the node's `/` and `/sys` | The filesystem collector can only measure mounts it can reach. The cgroup collector sees the agent's own cgroup, labeled `self`, and not the node's hierarchy. DMI files, which detect the cloud provider, are read from the container's `/sys`. |
| a user that may enter the directories above a mount | `statvfs` needs search permission on every directory in the path. The agent runs as an unprivileged user, so a mount below a directory that user cannot enter, such as a root-owned `0700` directory, is not measured. A mount of another type marks the collector degraded; an unreadable `overlay` mount other than `/` does not, because the filesystem under it is measured at its own mount. **Verify** on your nodes. |

System-wide files such as `meminfo`, `stat`, `loadavg`, `vmstat`, `diskstats` and the pressure files are not namespaced, so they usually describe the node even from an ordinary container. A runtime that virtualizes `/proc`, for example with LXCFS, changes that. **Verify** on your runtime.

Some things are never visible, with any settings, in v0.1. The agent reads no other process: the process collector reads only the agent's own `/proc/self`. It reads no kernel log and no journal, and it has no eBPF. It cannot see inside other containers, or other nodes. The agent measures other cgroups only if you list them in `collectors.cgroup.paths`.

## Kubernetes

`deploy/kubernetes/` holds the manifests, and `kustomization.yaml` ties them together:

| File | What it creates |
| --- | --- |
| `namespace.yaml` | The `sysora` namespace, labeled `pod-security.kubernetes.io/enforce: privileged`. |
| `serviceaccount.yaml` | The `sysora` service account, with no API token mounted. |
| `daemonset.yaml` | The `sysora-agent` DaemonSet. |
| `sysora.toml` | The agent configuration. Kustomize turns it into the `sysora-config` ConfigMap. |
| `kustomization.yaml` | Builds the four above, and sets the image. |

Kustomize adds a hash of the file to the ConfigMap name and writes the same name into the DaemonSet. A change to `sysora.toml` therefore changes the pod template, and the next `kubectl apply -k` rolls the agents, which is how a new configuration takes effect.

The namespace is labeled `privileged` because the pod uses host namespaces and `hostPath` volumes, which the baseline and restricted Pod Security profiles do not allow. Keep the namespace dedicated to the agent.

```mermaid
flowchart LR
  subgraph NODE["Node"]
    NROOT["Node root"]
    NSYS["Node sys"]
    NPROC["Node processes and network"]
  end
  subgraph POD["sysora-agent pod"]
    HOST["/host, read only"]
    HSYS["/host/sys, read only"]
    PROC["/proc of the node"]
    CONF["/etc/sysora, from the ConfigMap"]
    AG["sysora run"]
    RUN["/run/sysora, in memory"]
  end
  NROOT -- "mounted" --> HOST
  NSYS -- "mounted" --> HSYS
  NPROC -- "hostPID and hostNetwork" --> PROC
  HOST --> AG
  HSYS --> AG
  PROC --> AG
  CONF --> AG
  AG -- "writes the status file" --> RUN
```

### Install

The image tag in `deploy/kubernetes/kustomization.yaml` is `0.1.0-alpha.3`, the pre-release image on `ghcr.io`, and the DaemonSet names the image `ghcr.io/cspatric/sysora` without a tag. To run your own build, push it to a registry your cluster can pull from and change the `images` entry in `kustomization.yaml` to your image:

```yaml
images:
  - name: ghcr.io/cspatric/sysora
    newName: registry.example.com/sysora
    newTag: 0.1.0
```

Image tags from the release workflow are the version without the leading `v`. For the pre-release `v0.1.0-alpha.1` the registry lists one tag, `0.1.0-alpha.1`, with no `latest` and no `major.minor`. The workflow also asks for `major.minor` and `latest=auto`, which a release that is not a pre-release should produce. That has not run, so **Verify** it on the first stable release. Apply it:

```console
$ kubectl apply -k deploy/kubernetes
$ kubectl -n sysora rollout status daemonset/sysora-agent
$ kubectl -n sysora logs daemonset/sysora-agent
$ kubectl -n sysora exec daemonset/sysora-agent -- /usr/local/bin/sysora doctor
```

`kubectl logs` shows records and logs together. The configuration in `deploy/kubernetes/sysora.toml` logs in JSON, so every line is JSON: a record has a `record` field, and a log has `timestamp`, `level` and `fields`. The container runtime also tags each line with the stream, stdout for records and stderr for logs, which a log collector can route on.

### What the DaemonSet sets

| Setting | Value |
| --- | --- |
| Where it runs | Every Linux node. `tolerations` tolerates every taint. |
| Host namespaces | `hostPID: true` and `hostNetwork: true`, with `dnsPolicy: ClusterFirstWithHostNet`. |
| User | `runAsNonRoot`, uid and gid 65532. |
| Container | `allowPrivilegeEscalation: false`, `readOnlyRootFilesystem: true`, all capabilities dropped, `seccompProfile: RuntimeDefault`. |
| API access | `automountServiceAccountToken: false`. The agent never calls the API. |
| Identity | `NODE_NAME`, `POD_NAME` and `POD_NAMESPACE` from the downward API, so records carry the node, pod and namespace without a call to the API. |
| Mounts | The ConfigMap at `/etc/sysora`, read-only. An in-memory `emptyDir`, 16Mi, at `/run/sysora`. The node's `/` at `/host`, read-only, with `HostToContainer` propagation. The node's `/sys` at `/host/sys`, read-only. |
| Resources | Requests 20m CPU and 64Mi memory. A memory limit of 256Mi and no CPU limit. See [Resource sizing](#resource-sizing). |
| Probes | Startup, liveness and readiness probes, all running `sysora health`. See [Health probes](#health-probes). |
| Updates | Rolling, one node at a time, and a 15 second grace period. |

The configuration is `deploy/kubernetes/sysora.toml`: a 10 second interval, `paths.root = "/host"`, `paths.proc = "/proc"`, `paths.sys = "/host/sys"`, `mounts_file = "1/mounts"`, records on stdout only, logs in JSON, and the status file in the memory volume.

The cgroup collector measures the agent's own cgroup by default. To measure other cgroups on the node, list their paths in `collectors.cgroup.paths`, at most `max_cgroups` of them. A path may contain `*`, see [Wildcards in cgroup paths](configuration.md#wildcards-in-cgroup-paths). The scopes of a node's containers keep the cgroup path as their only label, see [Container names](#container-names).

## Container names

By default the series of a container carry only the cgroup path, which holds the container's identifier. With `[collectors.cgroup.names]` enabled, the agent also reads the container's name from the runtime and the series gain a `container` label. The settings and the rules are in [configuration.md](configuration.md#collectorscgroupnames).

### Access to the socket is equivalent to root

The agent asks the runtime for the list of containers over its Unix socket, `/var/run/docker.sock` by default, and that is the only request it sends. But whoever can connect to the Docker socket can ask Docker for anything, including a new container that mounts the host's root filesystem. **Access to the Docker socket is equivalent to root on the host.** That is why the setting is off by default, and why you should turn it on only where you accept that the agent's user holds that permission. It also weakens the hardening of the unit above: `NoNewPrivileges` and an empty capability set limit what the agent process does itself, and they do not limit what a runtime that it can reach does on its behalf.

Where it is available, prefer a read-only filtering proxy in front of the socket: a small service that exposes `GET /containers/json` and refuses every other request. Give the agent access to the proxy's socket and not to the runtime's, and point `socket` at it. The agent needs nothing else from the runtime. This page names no product, and the agent was not tested with a proxy.

When the setting is on, `sysora doctor` adds a `container names` line. It is a warning when the socket file belongs to root, because whoever can open it controls the host and the agent's user then holds root-equivalent access, and an `[info]` line when the file belongs to a user or cannot be read from where the command runs. It looks at the owner of the file and not at who can connect, so a line that is not a warning does not prove that the setting is safe.

### A systemd service

The socket belongs to a group, `docker` by default. Find it, and add that group to the service with a drop-in, which leaves the installed unit untouched:

```console
$ stat -c '%G' /var/run/docker.sock
docker
$ sudo systemctl edit sysora
```

In the editor, write:

```ini
[Service]
SupplementaryGroups=docker
```

Turn the setting on in `/etc/sysora/sysora.toml`, then run `sudo systemctl restart sysora`:

```toml
[collectors.cgroup]
paths = ["system.slice/docker-*.scope"]

[collectors.cgroup.names]
enabled = true
```

`sysora status` shows what the service saw: a missing socket is reported as `not_present` and a refused connection as `permission_denied`, in the note of the `cgroup` source. `sysora doctor` runs as the user who types it, so it tells you whether that user can open the socket and not whether the service can.

The lookup was run on a development host, as an ordinary user in the `docker` group, against Docker with the systemd cgroup driver. `SupplementaryGroups=` together with `DynamicUser=yes`, and the connection through the hardened unit (`ProtectSystem=strict`, `RestrictAddressFamilies=AF_UNIX`), were not run, because they need root on a test host. **Verify** both. To remove the setting, delete the drop-in and set `enabled = false`.

### Without root access

The user-level install can use names too. Your user must be allowed to open the socket, which usually means being in the `docker` group, and that is the same root-equivalent permission. A user who is not in the group sees `permission_denied` in the note of the `cgroup` source, the series stay unnamed, and the other series are not affected.

### Podman, containers and Kubernetes

- **Podman.** The Podman API service offers a Docker compatible socket. Set `socket` to its path. The agent strips the leading `/` of Docker's names and accepts Podman's without one, but this was tested against a fake server and not against Podman, rootful or rootless. **Verify**.
- **The agent in a container.** The socket has to be mounted into the container, which gives the container the same root-equivalent permission, and `socket` is the path inside the container and is not moved below `paths.root`. The commands and the manifests on this page do not do this. **Verify** before you use it.
- **Kubernetes.** Nodes run CRI runtimes. Their scopes are named like `cri-containerd-<id>.scope`, which the agent does not look up, and it does not speak the CRI. Labels stay the cgroup path. A wildcard still selects cgroups, but the layout under `kubepods.slice` depends on the Kubernetes version and on the cgroup driver, so check the paths on your node. **Verify**.

## Kernel log

The optional `kernel-log` collector reads `/dev/kmsg` (see [`kernel-log`](observability.md#kernel-log)). It is off by default and the default unit and container cannot run it, by design.

- **The kernel decides who may read it.** With `kernel.dmesg_restrict=0` any user may open `/dev/kmsg`. With `kernel.dmesg_restrict=1`, the value of the development host of this project, the open fails with `EPERM` unless the process holds `CAP_SYSLOG`, and the collector reports `denied` with the reason `permission_denied`. Changing the sysctl exposes the kernel log to every local user, so prefer granting the capability to the agent alone.
- **Under systemd,** the unit sets `PrivateDevices=yes`, `ProtectKernelLogs=yes` and an empty capability set, which together remove the device and the capability. A drop-in that turns the collector on has to set `PrivateDevices=no`, `ProtectKernelLogs=no`, `AmbientCapabilities=CAP_SYSLOG` and `CapabilityBoundingSet=CAP_SYSLOG`, and each of them loosens the unit. The agent still reads only. That drop-in was **not run on a real host** here, because the development host is not root: **Verify** it on your hosts.
- **In a container,** the device node must be present in the container and allowed by its device rules, and the capability added (`--cap-add SYSLOG` in Docker, `securityContext.capabilities.add: ["SYSLOG"]` in Kubernetes). The agent reads `/dev/kmsg` under its host root (`paths.root`), so a container that has the host's `/dev` mounted at the root path reads the host's log. A container runtime's own policy may still refuse it: **Verify**.
- **The kernel log is shared.** The ring buffer is the node's, not the container's, so every line the agent reads, including lines about other tenants' processes, stays in the agent's memory only as the typed fields of its events. The agent does not store raw lines.

## The system bus

The optional `systemd-units` collector connects to the D-Bus system bus and reads the state of the systemd units (see [`systemd-units`](observability.md#systemd-units)). It is off by default, and it exists only in a build with the `dbus` cargo feature.

- **Who may connect.** On the development host the socket `/run/dbus/system_bus_socket` is `srw-rw-rw-`, and a user without root could list the units and read their properties, which is how the bus daemon of a common distribution is set. The bus policy of your host decides, and not the agent: when the bus refuses a call the collector reports `denied`, and when the socket does not exist it reports `unsupported`. The authentication is `EXTERNAL`, which gives the bus the user id of the process, and nothing else is sent.
- **Under systemd,** the shipped unit allows `AF_UNIX` and does not hide `/run`, so the socket should be reachable with `DynamicUser=yes` and no capability. That was **not run** with the unit on a real host here, so **Verify** it, and the same for a unit that you hardened further.
- **In a container,** the socket has to be mounted into the container, at the path that `collectors.systemd_units.socket` has below `paths.root`. The container then has the same access to the bus as a host process with the user id that the bus sees. The agent calls only the methods on its read-only list, but a mounted socket does not enforce that for other processes in the container, so mount it only where you accept that. Nothing on this page mounts it. **Verify**: it was not run in a container here.
- **Remote hosts and user sessions** are out of reach: the collector reads the system manager of the host whose socket it sees, and not the user managers.

## The journal

The optional `journal` collector starts `journalctl` once a round and counts the entries of the systemd journal (see [`journal`](observability.md#journal)). It is off by default, it exists only in a build with the `journal` cargo feature, and it is the one place where the agent starts another program: the path comes from `collectors.journal.executables`, the arguments are fixed, the environment is empty but `LC_ALL=C`, and the call has a deadline, an output limit and an entry limit, see [Security](security.md).

- **Who may read the journal.** On the development host a user in the group `adm` and without root read the system journal. `journalctl` run by a user outside those groups sees only that user's own entries and says so on standard error, and the collector then reports `degraded` with the reason `limited` and names the groups `systemd-journal` and `adm`. That hint could **not be reproduced** here, because the development user is in `adm`: **Verify** it with a user that is in neither group. A file permission that refuses the read is reported as `denied`.
- **Under systemd,** the shipped unit runs the agent as a dynamic user without a supplementary group, so the journal is not readable until a drop-in adds `SupplementaryGroups=systemd-journal`. The child inherits the unit's sandbox: a read-only system, no capability, `AF_UNIX` sockets only and the system call filter `@system-service`. `journalctl` was **not run inside that unit**, so **Verify** both the group and the sandbox, and the same for a unit that you hardened further.
- **In a container,** the image holds the agent and its models and no `journalctl`, so the collector reports `unsupported`. Running it in a container needs a `journalctl` in the image and the journal directory mounted, and `collectors.journal.directory` set to where it is mounted below `paths.root`. Nothing on this page does that, and it was not run: **Verify**.
- **A host with no journal files** reports `unsupported`. A volatile journal under `/run/log/journal` was not tried. Only the journal that `journalctl` shows on the host is read: nothing is fetched from another machine.

## Netlink

The optional `sock-diag` collector (see [`sock-diag`](observability.md#sock-diag)) and the netlink event sources open `AF_NETLINK` sockets. They need no capability for TCP counts or for receiving link and route notifications, which was measured as an unprivileged user on the development host.

- **Under systemd,** the shipped unit has `RestrictAddressFamilies=AF_UNIX`, so the kernel refuses the socket and the collector reports `denied` with `permission_denied`. A drop-in with `RestrictAddressFamilies=AF_UNIX AF_NETLINK` allows it. The unit's `SystemCallFilter` was not checked against the netlink calls (`socket`, `bind`, `sendto`, `recvfrom`): **Verify** the collector under the shipped unit with that drop-in, which was not run here.
- **In a container,** the sockets of the container's own network namespace are counted, as `/proc/net/tcp` would show. A container runtime whose default seccomp profile refuses `AF_NETLINK` makes the collector `denied`; Docker's default profile allows it, which was **not run here**.

## Installing a model pack

The release ships one pack, `sysora-trained`, with three Nano models and Lab evidence only ([the model card](../models/sysora-trained/README.md)). The container image and a tarball install put it in `/usr/share/sysora/models`, and an npm install keeps it next to the binary. Without a pack the agent runs on its statistical observers. A pack is a directory with `manifest.toml` and one `.safetensors` file per model. See [The model pack](observers.md#the-model-pack).

1. Put the directory where `models.dir` points, `/usr/share/sysora/models` by default. `sysora models install <dir>` does it: it verifies the pack, copies the manifest and the files it lists, and checks the copy. It needs a `models.dir` that the user can write, so a regular user sets `models.dir` to a directory of their own. With `--force` it replaces a pack that is there and keeps the old directory as `<models.dir>.bak-YYYYMMDD-HHMMSS`.
2. Check it: `sysora models verify` compares every digest, and `sysora models list` shows which models load within `models.memory_budget_mb`. `models install` prints the same table.
3. Run `sysora reload`, or restart the agent. A reload reads the pack again and verifies every digest, and it keeps the models that run when the new pack does not verify. See [Reloading the configuration](configuration.md#reloading-the-configuration).

`sysora doctor` and the `models` line of `sysora status` show the result. A pack that fails a check is rejected and the agent keeps running.

The container image carries `sysora-trained` in `/usr/share/sysora/models`. To run another pack in a container, mount it read-only over that directory, which hides the pack of the image, or at the `models.dir` of your configuration. A ConfigMap holds at most 1 MiB, so it suits a manifest and not weights: deliver the pack as a volume that your platform fills. Nothing downloads a pack for you. A `sysora models pull` command is Conceptual.

## Running the sandbox

The `sandbox` feature of the CLI is off in the released binary. Where it is built in, the namespace tier needs unprivileged user namespaces, and `sysora sandbox check` says what the host allows.

- **Bare metal and VMs.** `user.max_user_namespaces` above zero. Ubuntu 23.10 and later can restrict unprivileged user namespaces with AppArmor (`kernel.apparmor_restrict_unprivileged_userns`). When the check reports the namespace backends unavailable for that reason, add an AppArmor profile that allows `userns` for the binary. Do not switch the restriction off for the whole host. Sysora ships no such profile yet: that is **not built**.
- **Docker.** The default seccomp profile blocks `unshare` and `mount`, so the container reaches the process tier at most. A custom seccomp profile that allows user namespaces gives the namespace tier. Do not use `--privileged` or `CAP_SYS_ADMIN` to get it. Both give the sandboxed command more than the sandbox removes.
- **Kubernetes.** The same applies to the `RuntimeDefault` profile. A pod that needs the namespace tier needs a profile that allows it, and the cluster policy (Pod Security Standards) may forbid that. Without it only the process tier is available.
- **cgroups.** Memory and process accounting needs a delegated cgroup v2 subtree (`systemd` user units have one with `Delegate=yes`). Without it the sandbox runs and reports no cgroup usage.
- **systemd hardening.** The unit of the agent is unchanged. A unit that runs `sysora sandbox` must not set `NoNewPrivileges=no`, `RestrictNamespaces=yes` or `SystemCallFilter` rules that block `unshare`, `clone` with namespace flags or `seccomp`.

This was verified on one host (Ubuntu 24.04, kernel 7.0, x86-64). Docker, Kubernetes and AppArmor behaviour above is **Verify**: it was not run here.

## Cloud notes

Environment detection is offline. It reads local files and environment variables, and never calls an instance metadata service or the Kubernetes API. It uses DMI files under `/sys/class/dmi/id`, the `hypervisor` flag in `/proc/cpuinfo`, the cgroup text of process 1 and the agent, marker files such as `/.dockerenv`, and a few environment variables. A probe that finds nothing says unknown and is not an error.

| Cloud | What identifies it, in order | Label |
| --- | --- | --- |
| AWS | DMI `sys_vendor` or `bios_vendor` is `Amazon EC2`; or `product_version` or `product_name` mentions `amazon`; or `/sys/hypervisor/uuid` starts with `ec2` (older Xen instances). Weaker hints when DMI says nothing: `AWS_EXECUTION_ENV` or `AWS_REGION`. | `cloud.provider=aws`, and `cloud.instance_id` when the board asset tag holds an `i-` identifier |
| Google Cloud | DMI `product_name` is `Google Compute Engine`, or `sys_vendor` is `Google`. A weaker hint: `K_SERVICE`. | `cloud.provider=gcp` |
| Azure | The fixed Azure DMI chassis asset tag, or `sys_vendor` with `Microsoft Corporation` and `product_name` with `Virtual Machine`. Weaker hints: `CONTAINER_APP_NAME` or `WEBSITE_SITE_NAME`. | `cloud.provider=azure` |

Oracle Cloud, Hetzner, Alibaba Cloud, Vultr, DigitalOcean and OpenStack are recognized from DMI in the same way. DMI always wins over an environment hint.

`sysora doctor` and `sysora status` print the result in the `environment` line. On a bare VM it reads, for example, `aws virtual machine`, `gcp virtual machine` or `azure virtual machine`. In a pod it adds the workload: `aws virtual machine, kubernetes pod sysora-agent-x7k2p in namespace sysora on node ip-10-0-3-17 (containerd)`. The same facts are the `resource` labels of every record, each present only when known: `cloud.provider`, `cloud.instance_id`, `orchestrator`, `container.runtime`, `virtualization`, `host.name`, `k8s.namespace` and `k8s.pod`.

Because nothing is fetched, the agent cannot report the region, the zone, the instance type, tags, or the account, project or subscription. The AWS instance id appears only when the platform puts it in DMI, and only for AWS. A VM whose DMI data is hidden or generic gets the provider `unknown`. It is still reported as a virtual machine when `/proc/cpuinfo` has the `hypervisor` flag. On ARM, where `/proc/cpuinfo` has no `flags` line, virtualization is `unknown`.

On managed Kubernetes, the nodes are VMs, so detection works from the node's DMI when the node's `/sys` is mounted and `paths.sys` points at it, as in the DaemonSet. Without that mount, the pod reads the DMI of its own `/sys`, which depends on the runtime. **Verify** on EKS, GKE and AKS nodes.

## The Hub

The Hub is optional. Agents run alone without it. To collect several hosts in one place, build or take a binary with the `hub` feature, see [the Hub](hub.md) for the model and [distribution](distribution.md#features) for what the features cost. The files are in `deploy/hub/`. None of them has been run against a real systemd host, a container registry or a Kubernetes cluster; the Hub itself is tested over loopback.

**systemd.** `deploy/hub/sysora-hub.service` runs `sysora hub start --hub-config /etc/sysora-hub/hub.toml` as a dynamic user with the same sandbox options as the agent unit, except that it may use IPv4 and IPv6 sockets. The state directory `/var/lib/sysora-hub` and the runtime directory with the API socket are created `0700`. Copy `deploy/hub/hub.toml` to `/etc/sysora-hub/hub.toml` and set `server_names` to the names agents will use.

**Container.** `Dockerfile.hub` builds the binary with `--features hub` into a distroless nonroot image with a volume at `/var/lib/sysora-hub`, port 7443 and a minimal `hub.toml`. Mount your own `hub.toml` over `/etc/sysora-hub/hub.toml`. The image has not been built in CI and is not published: the release workflow builds only the agent image.

**Kubernetes.** `deploy/hub/kubernetes/` is a kustomization with a one-replica StatefulSet and a 10 GiB volume claim, a ClusterIP Service on 7443, and a namespace that enforces the `restricted` Pod Security level. The Hub is one writer on one SQLite file, so replicas stay at 1. Expose the port to the agents with the Service type your cluster uses.

**Ports.** The Hub opens up to three endpoints. `listen` (7443) is for the hosts, and also for the one-time enrollment of hosts and of operators. `operator_listen` is off until it is set, and `7444` is the port the examples use. The API socket is local. Only `listen` must be reachable from the hosts. Expose `operator_listen` only to the networks that operators work from: it is a read-only API behind mutual TLS, and it is still one more port. `Dockerfile.hub`, the Service and the StatefulSet of `deploy/hub/kubernetes/` publish 7443 only, so a second `EXPOSE` or `containerPort` and a Service port are yours to add when you turn the operator listener on. A host that is not allowed to reach `operator_listen` can still use the local socket with `kubectl exec`.

**Certificates.** On its first start the Hub creates its own certificate authority under `data_dir/pki` and signs its server certificate for `server_names`. Every name that a host or an operator will use must be in `server_names`, or the TLS handshake fails; `--server-name` of the clients is for the case where the name in the address is not one of them. No public certificate authority is involved: the token carries the pin of the Hub's CA, and a host or an operator accepts a Hub only when its chain ends in that CA. Host certificates last 90 days and renew over the session. Operator certificates last 30 days (`operator_credential_lifetime`) and are not renewed, so an operator enrolls again with a new token. The identity file holds a private key, mode `0600`.

**Operator access.** Set `operator_listen = "0.0.0.0:7444"`, restart the Hub, and on the Hub host run `sysora hub enroll --tenant acme --name alice --role operator`. The operator runs `sysora hub join --role operator --identity PATH --token TOKEN --address HUB:7443` on their machine and then `sysora hub hosts --tenant acme --remote HUB:7444 --identity PATH`. An operator reads one tenant. Revoke with `sysora hub revoke --tenant acme --host OPERATOR_ID` (the id is in `sysora hub operators --tenant acme`). Enrolling, revoking, notifications and OpenTelemetry stay on the local socket. [The Hub](hub.md#operators-over-the-network) lists what an operator can read and the bounds.

**Notifications and OpenTelemetry.** Both are Hub features that a default build does not contain: build the binary with `--features hub,notify,otel` (or take the one you need), then add a `[notify]` or an `[otel]` table to `hub.toml`, see [configuration](configuration.md#the-hub-file). The Hub needs a route to the destination, and the destination must be in the `allow` list of its channel or of the exporter. Secrets are files or environment variables: with systemd, `LoadCredential=` in the unit and `credential:NAME` in the table. `sysora hub notify test CHANNEL --dry-run` and then without `--dry-run`, and `sysora hub otel test`, check a destination before the first incident. None of these has been run against a real Slack, Teams, PagerDuty or collector endpoint, **Verify** in your environment.

**Operating it.** Run the client commands where the API socket is, in a container with `exec`: `kubectl exec -n sysora-hub sysora-hub-0 -- /usr/local/bin/sysora hub enroll --tenant acme --hub-config /etc/sysora-hub/hub.toml`. Back up `data_dir` together, because `pki/` holds the CA and the store holds the credential directory. Losing the CA means every host must enroll again.

## Health probes

`sysora health` reads the status file. It prints nothing and exits 0 when the agent is running and the file is no older than three intervals. Otherwise it prints one line on stderr and exits 1. See [cli.md](cli.md#health).

| Platform | Probe |
| --- | --- |
| systemd | None built in. Run `sysora health` from your monitoring. |
| Docker | The image's `HEALTHCHECK`: `sysora health` every 30 seconds, with a 5 second timeout, a 30 second start period and 3 retries. |
| Kubernetes | Three exec probes running `/usr/local/bin/sysora health`. Startup: every 5 seconds, 12 failures allowed. Liveness: every 20 seconds, 3 failures. Readiness: every 10 seconds, 3 failures. Each has a 5 second timeout. |

At the default interval, a status file older than 30 seconds is stale. An agent whose loop has hung fails its probes from then on, and the kubelet restarts the container after the liveness probe has failed three times in a row. The limit follows the interval the agent wrote into the file, so changing `agent.interval` moves it. The probe and the agent must read the same `status.path`: keep the default location, or pass the same `--config` or `SYSORA_CONFIG` to both.

The status file proves that the loop turns. It does not prove that the sinks delivered the records. Delivery failures show up as `sinks ... failing` in `sysora status`, as `agent.sink_errors_total`, and as the `agent.sink_errors` default rule.

## Resource sizing

The targets are in [Observability](observability.md#initial-targets-to-validate-not-guarantees). They are targets to validate, not measurements:

- The agent without models: at most 100 MB resident memory.
- Models: up to a further 100 MB combined, as a ceiling. [ADR 0004](adr/0004-host-model-memory-budget.md) explains why.
- At most 1% of one core on average.

The deployment files use these starting points. They come from the targets, and they are not measurements:

| Where | Setting |
| --- | --- |
| systemd | `MemoryMax=256M`, `TasksMax=64` |
| Kubernetes | requests 20m CPU and 64Mi memory, limit 256Mi memory, no CPU limit |

Memory is bounded by construction. The series store holds at most `store.max_series` series of `store.capacity_per_series` points: at the defaults, the points take at most about 22.5 MiB. Models are loaded inside `models.memory_budget_mb`. The agent publishes its own numbers as `agent.memory_rss_bytes`, `agent.cpu_percent`, `agent.open_files`, `agent.threads` and `agent.tick_duration_seconds`, and the default rules `agent.memory` (150 MiB and 250 MiB) and `agent.cpu` (5% and 25%) raise findings when it leaves its budget. A first smoke measurement on one machine, with no model pack, shows about 5 MiB resident and 0.02% of one core at the default interval ([Observability](observability.md#first-measurement)), well below these starting points. Measure on your own hosts, then adjust the limits.

A pod memory limit below the baseline plus the model budget lets the kernel kill the agent when a large pack loads. Size the limit after you have measured with the pack you ship.

## Security trade-offs of host mounts

Observing a node from a pod needs mounts and namespaces that no ordinary workload has. This is a deliberate exposure, decided in [ADR 0008](adr/0008-cloud-native-agent-contract.md). What it means:

| You add | What the agent can see | If the agent were compromised |
| --- | --- | --- |
| `hostPID` | The node's process list through `/proc`. The agent reads only `/proc/self` and system-wide files. | It could read what is readable to uid 65532 in `/proc/<pid>` of any process, such as command lines. |
| `hostNetwork` | The node's interface counters and TCP statistics. | It shares the node's network namespace, so it could reach services that listen only on the node's loopback. The agent opens no connection. |
| `/` at `/host`, read-only | The node's mount points, for `statvfs`. | It could read every file on the node that user 65532 may read. A read-only mount stops writes, not reads. |
| `/sys` at `/host/sys`, read-only | Block devices, interface state, DMI data and the node's cgroups. | It could read sysfs. |

What limits the damage: the agent runs as uid 65532, so file permissions still apply (`/var/lib/kubelet` is normally not readable by that user, **Verify** on your nodes). It has no capability, no service account token, no way to gain privileges, a read-only root filesystem and the runtime's default seccomp profile. The agent never writes to the mounts, opens no port and makes no network call.

Things to check or limit:

- Kubernetes makes only the top mount read-only unless `recursiveReadOnly` is set on the volume mount, so a filesystem mounted below `/host` can stay writable where file permissions allow. The manifest does not set it. **Verify** the field, whether your Kubernetes version has it, and whether it can be combined with the `HostToContainer` propagation that the DaemonSet uses, before you rely on it. Docker has a related option, `bind-recursive`, and the kernel needs to be 5.12 or newer for recursive read-only mounts. **Verify**.
- The namespace is `privileged` for Pod Security, so any other workload put in it is unrestricted too.
- Leave out what you do not need. Without `hostNetwork` the agent describes the pod's network. Without the `/` mount it cannot measure the node's filesystems. Without `hostPID` it cannot read the node's mount table. You can also remove collectors with `collectors.enabled`. [What a container cannot see](#what-a-container-cannot-see) lists the effect.
- A seccomp profile and an AppArmor profile ship in `deploy/`, see [Confinement profiles](#confinement-profiles). They were not loaded into a container runtime or a kernel on a host with AppArmor, and no SELinux policy ships. **Verify.**

[SECURITY.md](../SECURITY.md) says how to report a vulnerability.

## Confinement profiles

[ADR 0045](adr/0045-confinement-profiles.md) records the decision. The agent does not confine itself: it keeps no code that drops capabilities or installs a filter, and the profiles are files that the operator, the container runtime or the service manager applies from outside. A profile limits what a flaw in the agent could do, and the agent works without one.

| File | For | What it does | What was checked |
| --- | --- | --- | --- |
| `deploy/systemd/sysora.service` | a systemd host | The settings of the [unit](#bare-metal-or-vm-with-systemd): no new privileges, no capability, a read-only system, no devices, `AF_UNIX` sockets only, no IP traffic, a system call filter. | `systemd-analyze security --offline=true` on systemd 255 gives an overall exposure of 1.0, rated OK. `systemd-analyze verify` complains only that `/usr/bin/sysora` does not exist on the machine where it ran. The one finding it lists, `UMask=`, is not changed: it would make the status file unreadable to other users. |
| `deploy/seccomp/sysora.json` | Docker, Podman, containerd and Kubernetes (`seccompProfile` of type `Localhost`) | Denies every system call that is not listed, with `EPERM`, on `x86_64` and `aarch64`, and it leaves out the 32 bit ABIs. It lists 94 calls: file reads and writes, the sockets and pipes of the runtime and the signal handler, memory, threads, clocks and process ids. It lacks `ptrace`, `mount`, `bpf`, `perf_event_open`, `unshare`, `setns`, `keyctl`, `kexec_load`, the module loaders, the `set*id` family, `chmod`, `chown`, `kill` and the others that a test lists. | A test parses the JSON and checks that the default is deny, that nothing dangerous is allowed and that the 43 calls observed with `strace -f` over 12 seconds of `sysora run` on this machine (`x86_64`, glibc build) are all allowed. The same list was applied as a systemd `SystemCallFilter` allowlist, and the agent ran 9 ticks under it and stopped cleanly on SIGTERM, while a list without `openat` could not even start it. It has not been loaded by Docker, Podman or Kubernetes, nothing was traced on `aarch64` or with the `musl` build, and a collector or a code path that did not run in those 12 seconds may need a call that is missing. **Verify** before you rely on it, for example by running it in the mode of your runtime that logs denials. |
| `deploy/apparmor/usr.bin.sysora` | hosts with AppArmor | Denies capabilities, every network family except `AF_UNIX`, `ptrace`, mounts and writes to `/sys` and `/proc/sys`, and allows reads of `/proc`, `/sys` and the configuration and the model pack, and writes under `/var/lib/sysora`, `/var/log/sysora` and `/run/sysora`. | `apparmor_parser -QKT` accepts it as an unprivileged user, and a test runs that when the parser is installed. It was not loaded into a kernel, which needs root, and nothing was run under it. **Verify.** A host that watches container names needs a rule for the runtime socket, and a pod that mounts the node at `/host` is covered by the `/host/proc` and `/host/sys` rules only. |

Use them like this. Docker: `docker run --security-opt seccomp=deploy/seccomp/sysora.json ...`. Kubernetes: copy the file to the `seccomp` directory of the kubelet on each node, and set `securityContext.seccompProfile` to `type: Localhost` with `localhostProfile: sysora.json`. AppArmor, as root: `apparmor_parser -r deploy/apparmor/usr.bin.sysora`.

Not built: an SELinux policy, a profile for the commands other than `run`, such as `models pull`, and any confinement from inside the process.

## Upgrading

The agent keeps its history in memory. A restart loses it, and ongoing conditions are raised again once they have held for `raise_after` rounds. Rules that need history stay quiet until it has built up again. The default forecast rules need 60 points, ten minutes at the default interval, and the default anomaly rules need 30 points, five minutes.

Configuration keys are strict, so a configuration written for a newer version fails on an older binary. Upgrade the binary first, then the configuration, and check the new file with the new binary before you restart:

```console
$ sysora config check --config /etc/sysora/sysora.toml
```

Read the [changelog](../CHANGELOG.md) before you upgrade.

- **systemd.** Install the new binary over `/usr/bin/sysora`, replace the pack with `sudo sysora models install --force --config /etc/sysora/sysora.toml share/sysora/models` from the new tarball, and run `sudo systemctl restart sysora`. `--force` keeps the pack it replaces as `/usr/share/sysora/models.bak-YYYYMMDD-HHMMSS`, which you can remove once the new one loads. Check with `sysora doctor`.
- **Docker.** Build or pull the new image, then `docker rm -f sysora` and run it again with the same options.
- **Kubernetes.** Set the new tag in `deploy/kubernetes/kustomization.yaml` and run `kubectl apply -k deploy/kubernetes`. The DaemonSet rolls one node at a time. Follow it with `kubectl -n sysora rollout status daemonset/sysora-agent`.

## Reloading the configuration

The agent reads its configuration again on `SIGHUP`. Which tables a reload applies, and which ones need a restart, is in [Reloading the configuration](configuration.md#reloading-the-configuration). Check the file first with `sysora config check`: a file that does not validate is not applied, and the agent keeps running on the previous one.

- **systemd.** The unit has `ExecReload=/bin/kill -HUP $MAINPID`, so `sudo systemctl reload sysora` reloads. `sudo sysora reload --config /etc/sysora/sysora.toml` does the same and prints what was applied. The unit runs with `DynamicUser`, so a user other than root cannot signal the agent. **Verify** `systemctl reload` on your systemd version: it was not run against a real systemd in this repository.
- **Docker.** `docker kill --signal=HUP sysora` sends the signal, and `docker exec sysora sysora reload` runs the command inside the container. **Verify** both on your runtime.
- **Kubernetes.** The supported way to change the configuration is the rollout above, because the hash in the ConfigMap name replaces the pods. To reload a running pod, `kubectl -n sysora exec <pod> -- /usr/local/bin/sysora reload` signals the agent after the mounted file has changed. A ConfigMap volume is refreshed by the kubelet after a delay, and the rollout makes this unnecessary. **Verify** on your cluster.

`sysora reload` waits for the agent to answer and exits 0 when the reload was applied or held nothing to change, and 1 when it was rejected, with the reason. Every attempt is also in the log, in the `reload` section of the status file and in `agent.reloads_total`.

## Uninstalling

Sysora installs no package, no kernel module and no user account, and writes only to the paths in its configuration. There are three exceptions. `sysora init` writes the configuration file that you choose, and a backup of the file it replaces. `sysora agent start` writes `agent.log` in the state directory, and moves it to `agent.log.1` when it is large. `sysora models install` keeps a pack that it replaces next to `models.dir`, as `<models.dir>.bak-YYYYMMDD-HHMMSS`.

- **systemd.** Run `sudo systemctl disable --now sysora`. Remove `/etc/systemd/system/sysora.service`, `/usr/bin/sysora`, `/etc/sysora` and `/usr/share/sysora`, and `/etc/systemd/system/sysora.service.d` if you added a drop-in, then `sudo systemctl daemon-reload`. systemd removes `/run/sysora` when the service stops. Remove `/var/log/sysora` if you do not need the records, and `/var/lib/sysora`, which holds the trace only if the recorder was on. systemd keeps both directories on after the service stops. With `DynamicUser` it may store them under `/var/log/private/sysora` and `/var/lib/private/sysora`, with the paths above as links to them. **Verify** on your systemd version.
- **Docker.** `docker rm -f sysora`, then `docker rmi` for the image.
- **Kubernetes.** `kubectl delete -k deploy/kubernetes` removes the namespace and everything in it, including the ConfigMap. The agent leaves nothing on the nodes, because its only writable volume is in memory.
