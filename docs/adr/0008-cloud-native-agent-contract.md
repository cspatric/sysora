# 0008. Cloud-native agent contract: stdout, status file, offline detection, host paths

- **Status:** Accepted
- **Date:** 2026-12-11
- **Deciders:** Project owner

## Context

The agent has to run in three places with the same binary and the same configuration model: a bare metal host or VM under systemd, a container, and a Kubernetes DaemonSet that observes the node it runs on. Each place has its own conventions:

- containers log to stdout and stderr and let the platform collect them;
- orchestrators decide whether a container is alive with probes, and a probe must not need a port that someone has to open and secure;
- hardened clusters run containers as a non-root user with a read-only root filesystem and no capabilities, and often block the cloud metadata address and the egress of monitoring pods;
- a pod sees its own namespaces, so observing the node needs explicit mounts.

[ADR 0003](0003-self-contained-observability-stack.md) already rules out a required external stack, and [ADR 0006](0006-ship-small-models-with-the-install.md) requires the agent to work offline from the first start. Those two give the base. This ADR fixes the rest of the contract between the agent and the platform it runs on.

## Decision

The agent follows this contract. Each point is implemented in v0.1 and tested.

1. **Records on stdout, logs on stderr.** Findings and incident changes are written as JSON lines on stdout by the `stdout` sink, which is the default. The agent's own logs go to stderr, as text or JSON, and never mix with records. A rotating file sink exists for hosts that prefer files.
2. **Health through a status file and an exec probe, not a port.** Every round the agent writes `status.path` atomically (a temporary file, then a rename). `sysora health` reads it. It prints nothing and exits 0 when the agent is running and the file is younger than three intervals. Otherwise it prints one line on stderr and exits 1. The agent opens no listening port.
3. **Offline environment detection.** `sysora-cloud` identifies the provider, orchestrator, container runtime and virtualization from local evidence only: DMI files, the `hypervisor` flag in `/proc/cpuinfo`, cgroup text, marker files and environment variables. It makes no call to an instance metadata service or to the Kubernetes API and starts no subprocess. A probe that fails is reported as unknown, never as an error. Pod, namespace and node names come from environment variables that the operator sets with the downward API.
4. **`HostPaths` for node observation.** Every collector reads through `paths.root`, `paths.proc` and `paths.sys` and never through a hard-coded path. A pod that has the node's `/` and `/sys` mounted, and `hostPID` and `hostNetwork`, observes its node by configuration alone. The same indirection lets tests run the agent against a fake root.
5. **Read access only.** The agent runs as an unprivileged user with no Linux capability. It reads files and calls `statvfs`. It writes only the status file and the sinks that the operator configures. It makes no network call and opens no port.
6. **Bounded memory.** The series store has fixed limits (`capacity_per_series` points per series and `max_series` series, with 360 and 4096 as the defaults). Models are loaded inside a memory budget ([ADR 0004](0004-host-model-memory-budget.md)). A rejected sample or model is counted and reported, not stored.

[configuration.md](../configuration.md) lists every key involved. [deployment.md](../deployment.md) applies the contract to systemd, Docker and Kubernetes.

## Alternatives considered

- **An HTTP health endpoint (`/healthz`, `/readyz`)** — the most common convention, and cheap for the kubelet to call. It needs a listening socket and an HTTP server in an agent that has a single synchronous loop and no async runtime. With `hostNetwork` the port belongs to the node and can collide with other services. The port also has to be firewalled and audited. An exec probe needs none of this and works in a distroless image because the probe is the agent binary itself. The cost is a process start per probe.
- **Calling the instance metadata services** — AWS, GCP and Azure expose region, zone, instance type and tags there, which would make better labels. The addresses differ per cloud, AWS has two protocol versions, hardened clusters often block them from pods, and the call is a network dependency that contradicts the offline start. A server-side request forgery in any component that reaches the address exposes credentials. We prefer not to carry that risk in a monitoring agent.
- **A sidecar exporter** — a second container per pod that reads the agent's state and serves it over HTTP. It adds a container, a port and its own failure modes to solve a problem that a file and stdout already solve. Records are plain JSON lines, so an operator who wants a sidecar can still add one.
- **Detect the cloud with a subprocess such as `dmidecode`** — needs root and a binary in the image. Reading `/sys/class/dmi/id` needs neither.
- **Run the agent as root, or with `CAP_SYS_PTRACE` or `CAP_DAC_READ_SEARCH`, to see more** — the agent reads system-wide files that unprivileged users can read. Extra privilege would only enlarge the damage of a bug.

## Consequences

- **Positive:**
  - One binary and one configuration model for systemd, Docker and Kubernetes.
  - Nothing to expose or secure on the network. The agent makes no outbound connection, so it works on an air-gapped host and through a restrictive egress policy.
  - A read-only root filesystem, a non-root user, dropped capabilities and a distroless image all work. The only writable path is the status directory, which can be an in-memory volume.
  - Every behavior can be tested without privilege against a temporary directory used as the root.
- **Negative:**
  - **Observing a node needs host mounts, and they are a deliberate exposure.** The node's `/` is mounted read-only so the agent can call `statvfs` on the node's mount points, the node's `/sys` is mounted for cgroups and block devices, and `hostPID` and `hostNetwork` give the pod the node's process and network views. The agent reads only the files its collectors name, but a compromised agent could read every file on the node that user 65532 can read, and could list the node's processes. A read-only mount prevents writes, not reads. [deployment.md](../deployment.md#security-trade-offs-of-host-mounts) lists what to limit, and [SECURITY.md](../../SECURITY.md) describes how to report a problem.
  - Without those mounts the agent still runs, but it sees less. [deployment.md](../deployment.md#what-a-container-cannot-see) gives the list.
  - Detection is limited to what the guest can read. It cannot report a region, a zone or an instance type. The AWS instance id appears only when the platform exposes it in DMI. A hypervisor that hides DMI is reported as unknown. Architectures that have no `flags` line in `/proc/cpuinfo` (ARM) give no virtualization answer.
  - The exec probe starts a process on every probe period. The status file proves that the loop ran recently, not that the sinks delivered the records. Delivery failures are reported in the status file and as `agent.sink_errors_total`, so alert on those as well.
  - The status directory must be writable. A fully read-only container needs an in-memory volume there.
  - Collection is Linux only and reads cgroup v2. On a host that uses cgroup v1 the cgroup collector reports itself unavailable and the other collectors continue.
- **Follow-ups:**
  - Provide seccomp and AppArmor profiles for the agent (Conceptual).
  - Decide whether to accept opt-in resource labels from the configuration, for values that detection cannot know, such as region and zone.
  - A remote transport (gRPC with mTLS to the Hub) will be the first outbound connection and needs its own ADR. Until then the statements above about no outbound connection hold.
  - Revisit a bounded loopback endpoint only if a platform appears where exec probes are not available.
