# 0047. A tiered sandbox built without `unsafe` code

- **Status:** Accepted
- **Date:** 2026-12-18
- **Deciders:** Project maintainers

## Context

Sysora must run commands that it did not write: a repository's tests, a build, an external MCP server. The code is untrusted and may be hostile. The brief for milestone I5 asks for tiers, honest reporting of what each tier enforces, a refusal to run when the available tier is weaker than the policy needs, and an escape test suite per tier.

Constraints:

- The workspace forbids `unsafe` code. `fork` followed by `pre_exec`, the usual way to apply namespaces and seccomp between fork and exec, needs it.
- Hosts differ: unprivileged user namespaces may be off, AppArmor may restrict them, containers may block `unshare` and seccomp, and non-x86 targets exist in CI.
- Linux on this host: kernel 7.0, unprivileged user namespaces, Landlock ABI 8, cgroup v2 with delegated `memory` and `pids` controllers, `bwrap` 0.9.0 and rootless `podman` without images.

## Decision

We build the sandbox in `sysora-sandbox` with these rules:

1. **Re-executed helper, no `unsafe`.** The parent starts a helper program (`sysora-sandbox-helper`, or any binary that calls `helper_main`, like `sysora`) with the request as an argument. The helper has two stages: stage 1 creates the user, mount, PID, network, IPC and UTS namespaces and maps the user; stage 2 is PID 1 of the new namespace, builds the root, then locks itself in and `exec`s the payload. All system calls go through the `nix`, `rustix`, `landlock` and `seccompiler` crates.
2. **Tiers, ordered.** `process` < `namespace` < `microvm`. Backends: `native-namespaces` and `bubblewrap` (namespace), `native-process` (process), `container` (namespace, a rootless `podman` argument builder only, never run), `microvm` (always reported unavailable). A caller states the weakest tier it accepts. `Report::select` never returns a weaker one, and `Sandbox::run` returns `TierTooWeak` instead of falling back.
3. **Honest detection.** `Sandbox::detect` runs a real end-to-end self test for each backend and reports `available` with what was enforced, or `unavailable` with the reason. Each run result lists every enforcement item as `enforced`, `partial` or `not enforced`.
4. **Layers inside the helper.** A tmpfs root with read-only system directories, a synthetic `/etc` and `/dev`, a masked `/proc`, the workspace as the only writable path, `pivot_root` and a remount read-only; rlimits; Landlock (filesystem, network and signal scope, best effort by ABI); `no_new_privs`; all capabilities dropped; not dumpable; two stacked seccomp filters (an allowlist that denies by default with `EPERM`, and a last-installed filter that returns `ENOSYS` for `clone3` so that C libraries fall back to `clone`, whose flags the allowlist can inspect). Sockets are limited to `AF_UNIX`. The environment is cleared and rebuilt from an explicit allowlist.
5. **Accounting.** Output is captured with a head and a tail and an explicit omitted-bytes marker, a wall clock limit kills the whole process group, and when a delegated cgroup exists the run is placed in a sibling cgroup with `memory.max`, `memory.swap.max`, `pids.max` and `memory.oom.group`, and `memory.peak`, `pids.peak`, CPU time and OOM events are read back.
6. **Escape suites.** `tests/escape.rs` runs 14 attack checks against each native backend and `bubblewrap` and shows a skip when a backend is unavailable.

## Alternatives considered

- **`fork` + `pre_exec` with `unsafe`.** Simpler, but the workspace forbids `unsafe` and a mistake there is a memory-safety bug in the privileged part.
- **`hakoniwa` or another sandbox crate.** The one we looked at is LGPL, which the project's license policy does not allow. Others do not cover the tiers or the honest reporting.
- **Only `bwrap`.** It is installed on many hosts but not all, it was affected by an advisory in the version on this host (GHSA-pxhw-h44j-8pfx, reported fixed in 0.12.0, which we have **not verified**), and we want a path that does not depend on a setuid or external binary. It stays as a second backend through a fixed argument vector built from typed settings.
- **Containers as the primary tier.** Needs an image and a daemon or `podman`, and often runs without the privileges that a nested user namespace needs. The argument builder exists, the execution does not.
- **A microVM.** The strongest isolation, and the tier that untrusted native code should eventually require, but it needs a hypervisor, a guest image and a protocol. Not built.

## Consequences

- **Positive:** a working namespace tier with no setuid helper and no `unsafe`, a process tier for hosts without user namespaces, a result that always says what was enforced, and a refusal instead of a silent downgrade.
- **Negative:** known limits, all reported or documented: `RLIMIT_NPROC` is per user and approximate, exact only with `pids.max`; `RLIMIT_AS` can break runtimes that reserve large address ranges; the process tier has no `/proc` and cannot contain a `setsid` daemon without a cgroup (the escape suite shows this as a visible known gap); `bubblewrap` under-reports CPU time in `rusage` (the cgroup value is authoritative) and maps signals to exit codes; the seccomp allowlist exists only for x86-64, and other architectures report the native tiers as unavailable.
- **Follow-ups:** run the suites on other kernels and distributions (only one host was tested), add the aarch64 allowlist, run the container backend and write its escape results, build the microVM tier, verify the `bwrap` advisory, and document an AppArmor profile for hosts that restrict user namespaces.
