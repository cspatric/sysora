# 0017. Container names from the runtime socket, off by default

- **Status:** Proposed
- **Date:** 2026-12-14
- **Deciders:** Project owner

## Context

The cgroup collector labels the series of a container with the path of its scope, such as `system.slice/docker-<64 hexadecimal digits>.scope`. A finding about that scope names an identifier, and the reader has to translate it with the runtime's own tools. The identifier also changes each time the container is created again, so a list of paths written by hand is stale after the next deployment. The collector accepts `*` in a path component, which finds the new scopes, and it leaves the names open.

The name of a container is known to the runtime only. The cgroup path and `/proc` carry the identifier. The files that the runtime keeps in its data directory carry the name too, but their layout belongs to the runtime and its version, and by default only root can read them.

[ADR 0008](0008-cloud-native-agent-contract.md), point 5, says that the agent reads files and calls `statvfs`, makes no network call and opens no port. [CONTRIBUTING.md](../../CONTRIBUTING.md) asks for an ADR before a change that opens a network connection. A request over a Unix socket is not a network call, but it is a request to another process, answered with the authority of the socket. For Docker, the permission to open its socket is equivalent to root on the host.

## Decision

We will add an optional lookup, `collectors.cgroup.names`, and leave it off by default. When it is on, the cgroup collector sends one fixed request, `GET /containers/json`, over the Unix socket named by `socket` (`/var/run/docker.sock` by default), and keeps only the identifier and the names from the answer. The `container` label is added to the series of a scope that the runtime names. The `cgroup` label stays.

The lookup is bounded and cannot stop the round:

- The request is a constant. No value from the host reaches it, and no other verb or path is sent.
- The whole exchange has a deadline (`timeout`, 500 ms by default) and the answer is capped at 4 MiB.
- A name is accepted only if it matches `[A-Za-z0-9][A-Za-z0-9_.-]{0,127}`. Anything else is ignored, because the answer is untrusted input.
- It runs on one thread, and a lookup that has not returned is never started twice.
- Names are cached, and a container that the runtime did not list is asked for again only after `retry` (30 s by default).
- A failure leaves the series unnamed and appears as a note on the collector, with the reason: the socket is missing, may not be opened, did not answer in time, or answered something else.

This is an exception to point 5 of ADR 0008 and to nothing else in it. The agent still opens no port, makes no network call and writes nothing new.

## Alternatives considered

- **Read the runtime's files on disk.** The layout is private to each runtime and version, rootless setups keep it elsewhere, and reading it needs the same privilege as the socket, without an interface that the runtime promises to keep.
- **A table of identifiers and names in the configuration.** It needs an operator to maintain it, and it is stale after the next deployment. It is also the kind of predefined mapping that the project avoids.
- **Run the runtime's command line client.** ADR 0008 keeps subprocesses out of the agent, the image would need the client, and the socket permission is needed anyway.
- **The container runtime interface or the Kubernetes API.** Both need credentials and a connection to a server. On Kubernetes, the pod, namespace and node names already come from the downward API, as ADR 0008 decided. Scopes of the form `cri-containerd-<id>.scope` are deliberately not looked up.
- **A filtering proxy in front of the socket.** It limits what the agent could ask for, and the deployment guide recommends one where the socket is not acceptable. The agent does not ship one.
- **Leave every scope unnamed.** This stays the default, and the operator translates by hand.

## Consequences

- **Positive:**
  - Findings and series about a container carry its name, without a mapping to maintain.
  - A host that does not turn the setting on is unchanged.
- **Negative:**
  - **Turning it on enlarges what a compromised agent can do.** The agent normally runs unprivileged with no capability and can read what its user can read. With access to the Docker socket, it can ask the runtime for anything, and for as long as the setting is on, the damage of a bug in the agent is root on the host. The documentation says so and recommends a read-only filtering proxy where that is not acceptable.
  - The list that the runtime answers also holds the command and the labels of each container. The agent reads that answer into memory, keeps the identifier and the names, and drops the rest. It does not log or record the rest.
  - The series of a container changes identity once, when its name becomes known, and the new series starts without the history of the old one.
  - Container names can be sensitive. Records carry them, and there is no redaction.
  - One more thread exists while the setting is on. A connect to a socket whose backlog is full has no timeout of its own: the round stops waiting at the deadline, and the thread can stay blocked. This follows from the code and was not tested.
- **Follow-ups:**
  - Verify, and until then keep marked as such: Podman's compatible API on a real host (only a fake server covers it), rootless Podman, the `cgroupfs` driver with a real runtime, containerd and CRI-O.
  - Verify the setting under the hardened systemd unit with `SupplementaryGroups=` and `DynamicUser=yes`. Only an ordinary user in the `docker` group, without the unit, was tried.
  - Decide whether to publish a recipe for a read-only filtering proxy.
  - The project owner decides whether this ADR is accepted. Until then the setting stays off by default, and the lookup can be removed without touching the rest of the collector.
