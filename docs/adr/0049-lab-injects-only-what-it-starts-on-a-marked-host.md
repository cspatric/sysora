# 0049. The Lab injects only what it starts, on a host that is marked and does not look like a server

- **Status:** Accepted
- **Date:** 2026-12-19
- **Deciders:** Project owner

## Context

The Lab injects faults to produce labeled runs. The first scripts did it on whatever machine ran them, as the user, with no check on what else the machine was doing. The catalog now holds CPU, memory, disk, inode, I/O, descriptor, process, network and dependency faults, and some of them can hurt a host that has real work: a memory fault takes memory from everything else, a disk fault fills a filesystem, a shaped network drops real traffic. A fault runner also has to leave nothing behind when it fails or is killed.

Facts that bear on the choice:

- The development machine is a laptop that the owner shares with other work. It runs containers that the Lab must never touch, and it has no root access for the Lab.
- Unprivileged mechanisms exist: user-level systemd scopes with `MemoryMax`, `CPUQuota`, `TasksMax` and `RuntimeMaxSec`, user, mount and network namespaces from `unshare`, bounded `tmpfs` mounts, `RLIMIT_NOFILE`, and `tc` inside a private network namespace. On this host a user namespace cannot be made from inside a systemd user unit, and the `io` controller is not delegated to the user manager.
- The agent observes a mount through the mount namespace it runs in, so a filesystem fault is visible only if the agent shares the mount namespace of the fault.

## Decision

We will inject faults only with mechanisms that need no privilege, and only into things that the runner itself starts: scopes it names, namespaces it creates, temporary files under a directory it owns. The runner will refuse to start unless the operator passes `--disposable` and a marker file that the operator created with `sysora-lab mark` exists and names this host, by a digest of the machine id. It will also refuse when the host's own state looks like a server: running container scopes, Kubernetes pods, more than 60 running system services, more than three TCP ports that listen beyond loopback, a load above half a core per core, or low available memory. The operator can accept one of these rules with `--accept RULE=REASON`, and the run manifest records every acceptance and its reason. The flag and the marker cannot be accepted away.

The agent of a run starts in its own user and mount namespace, and in a network namespace for a network fault, and the runner records that choice in the timeline. Every process the runner starts has a lifetime bound: a unit has `RuntimeMaxSec`, a workload has its own deadline, the agent runs under `timeout`. The runner stops everything on a normal end, on SIGINT, SIGTERM and SIGHUP, and on a failure. `sysora-lab clean` stops leftover units after a kill that no process survives.

## Alternatives considered

- **Run the faults as root in a virtual machine only.** It is the safest and it is the right place for the VM environments of the plan, but no VM is available to the Lab, and it would leave the laptop unmeasured.
- **A guard that is only a flag.** A flag says nothing about the host, and a script copied to a production server would run.
- **A hard allow list of hosts.** It needs a registry that the project does not have. The marker, made on the host, is the smallest thing that cannot be copied by mistake.
- **Detect servers by name or by installed packages.** It would be a table of application names. The guard reads the host's own state through `HostPaths`, so it is tested on fake trees.

## Consequences

- **Positive:** a fault cannot reach another user's process or a system setting. A failed run leaves a bounded, named leftover that one command removes. The guard rules are tested against fake host trees, including the refusals.
- **Negative:** faults that need a controller or a privilege are unsupported on a host without them, and the support file says why: the `io` limit here, and a hung mount, which needs a FUSE server that the runner does not build. A laptop with containers needs explicit acceptances to run at all.
- **Follow-ups:** run the catalog on the virtual machines R2 and R4 of the research plan, where the acceptances should not be needed, and decide then whether a hung mount is worth the FUSE server.
