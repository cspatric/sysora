# Sandbox

`sysora-sandbox` runs a command that Sysora did not write inside layers that limit what it can read, write, reach and consume, and says exactly which layers it could apply. [ADR 0047](adr/0047-tiered-sandbox-without-unsafe-code.md) records the design. The crate and the commands are behind the `sandbox` feature of `sysora-cli`. The per-host agent does not link it.

## Tiers and backends

A tier is a strength. A caller states the weakest tier it accepts, and a run is refused when no available backend reaches it. There is no silent fallback.

| Backend | Tier | What it is | State |
| --- | --- | --- | --- |
| `native-namespaces` | namespace | user, mount, PID, network, IPC and UTS namespaces, a tmpfs root, `pivot_root`, Landlock, seccomp, capabilities dropped, rlimits | Built and tested |
| `bubblewrap` | namespace | the same intent through a fixed `bwrap` argument vector built from typed settings, with the same seccomp program and rlimits | Built and tested |
| `native-process` | process | Landlock on the host paths, seccomp, `no_new_privs`, rlimits, a private temporary directory, no namespaces | Built and tested |
| `container` | namespace | a rootless `podman` command line | The argument builder exists and is tested. **Not built:** nothing runs it, and the escape suite does not cover it |
| `microvm` | microvm | a virtual machine | **Not built.** Always reported unavailable |

`sysora sandbox check` runs a real end-to-end self test per backend (a small program that must start and exit inside it), then prints `available` with what was enforced or `unavailable` with the reason. It also reports whether a delegated cgroup is usable. Exit status is 0 when at least one backend is available.

On x86-64 only. The seccomp allowlist is defined for x86-64. On any other architecture the native tiers and `bubblewrap` report `unavailable` with that reason. aarch64 is **not built**.

## Running a command

```
sysora sandbox run [--tier process|namespace|microvm] [--backend NAME]
                   [--workspace DIR] [--read-only PATH]... [--env NAME=VALUE]...
                   [--timeout SECONDS] [--memory MIB] [--format text|json] -- COMMAND [ARG]...
```

- The default tier is `namespace`. A host that only reaches `process` refuses the command unless `--tier process` is passed.
- The workspace (`.` by default) is the only writable path and appears as `/work`. `--read-only` adds paths that can be read. Everything else of the host is absent.
- The environment is cleared. A small allowlist is set (`PATH`, `HOME=/work`, `LANG`, `TMPDIR`), and `--env` adds to it. The caller's environment is never inherited.
- The command is an argument vector. No shell runs it.
- Defaults: 60 s of wall and CPU time, 2 GiB of memory, 128 processes, 256 open files, 256 MiB per file, 256 KiB of captured output per stream and 64 MiB of temporary space. The limits are bounded by constants in the crate (an hour of wall time at most).

The result (`--format json` prints all of it) holds the command, the backend and tier used, how it ended (exit code, signal, wall clock timeout or failure to start), the duration, the head and tail of stdout and stderr with an explicit marker of the omitted bytes, user and system CPU time and peak resident memory, cgroup usage when a delegated cgroup exists (`memory.peak`, `pids.peak`, CPU time, OOM kills), whether leftover processes were killed, and the list of enforcement items, each `enforced`, `partial` or `not enforced` with the reason.

## What each layer does

| Layer | Effect |
| --- | --- |
| Namespaces | the command sees a new root, its own PID space, no network devices, its own hostname and IPC |
| Root | a tmpfs with read-only `/usr`, `/bin`, `/sbin`, `/lib*`, a synthetic `/etc`, a small `/dev`, a masked `/proc`, a tmpfs `/tmp`, the workspace at `/work`; the root is then remounted read-only and the old root is detached |
| rlimits | processes, address space, CPU time, open files, file size, no core dumps |
| Landlock | filesystem, network and signal scoping as far as the kernel ABI allows, reported `partial` when the ABI is older |
| `no_new_privs`, capabilities | no privilege gain, all capability sets empty, not dumpable |
| seccomp | an allowlist that returns `EPERM` for everything else. `socket` only for `AF_UNIX`, `clone` only without `CLONE_NEW*`, no `TIOCSTI` or `TIOCLINUX`, `clone3` answers `ENOSYS` so that libraries fall back to `clone` |
| Wall clock | the whole process group is killed when the limit is reached |
| cgroup (when delegated) | `memory.max`, `memory.swap.max`, `pids.max` and `memory.oom.group` in a sibling group, and the whole group is killed at the end |

## Escape suite

`crates/sandbox/tests/escape.rs` runs the same 14 attack checks against every available native backend and `bubblewrap`. A backend that is unavailable shows a visible skip.

Checks: a control write that must work, reading outside the workspace, writing the base image, network (a Unix socket works, TCP does not), the environment allowlist, a fork bomb, allocation limit accuracy, a daemon that outlives its parent, signalling outside, `/proc` leaks, symbolic link escapes, privileged system calls (`mount`, `unshare`, `ptrace`, `io_uring`, `bpf`), capabilities, and output truncation with the wall clock and CPU limits.

Result on the development host (kernel 7.0, Ubuntu 24.04, x86-64, `bwrap` 0.9.0): 41 passed, 0 failed, 1 ignored. The ignored check is the capability check at the process tier, which has no `/proc` to read them from. It is shown as a known gap, not hidden. Mutation checks confirm that the suite catches a faked seccomp apply, a Landlock rule that opens `/`, and an environment that is not cleared.

These results are for one host. Other kernels, distributions, AppArmor policies and container runtimes are **not verified**. Run `sysora sandbox check` where the sandbox will be used.

## Known limits

- `RLIMIT_NPROC` counts all processes of the user, so it is approximate. Only a delegated cgroup gives an exact process limit.
- `RLIMIT_AS` can stop language runtimes that reserve large address ranges. Raise `--memory` for them.
- The process tier has no `/proc` and no mount namespace. It cannot contain a daemon that calls `setsid` unless a cgroup is available, and the suite lists that as a known gap. Do not use it for untrusted native code.
- `bubblewrap` under-reports CPU time in `rusage`, and maps a signal death to an exit code of 128 plus the signal. The cgroup value is the reliable one.
- Kernel bugs are outside this design. Namespaces and seccomp reduce the kernel surface and do not remove it. The `microvm` tier is the answer for code that must be treated as hostile native code, and it is not built.
- `bwrap` 0.9.0 is affected by an advisory (GHSA-pxhw-h44j-8pfx) that is reported fixed in 0.12.0. **Verify** this before relying on the `bubblewrap` backend. The native namespace backend does not use it.

## What the host must allow

- **Namespace tier:** unprivileged user namespaces (`kernel.unprivileged_userns_clone` where it exists, and `user.max_user_namespaces` above zero). Ubuntu 24.04 can restrict them with AppArmor (`kernel.apparmor_restrict_unprivileged_userns`). A profile that allows them for the binary is needed then, and the check reports `unavailable` until it exists.
- **In a container:** the default Docker and Kubernetes seccomp profiles block `unshare` and `mount`, so only the process tier is reachable unless the container is given a profile that allows user namespaces. Do not add `CAP_SYS_ADMIN` or `--privileged` to get the namespace tier: that undoes what the sandbox is for. See [deployment](deployment.md#running-the-sandbox).
- **Landlock:** a kernel with Landlock enabled. Older ABIs give `partial`.
- **cgroup limits:** a delegated cgroup v2 subtree with `memory` and `pids`. Without it the run still works and the result says no cgroup accounting was available.

## Use by the Coder

`sysora fix` ([cli.md](cli.md#fix)) runs the tests of a repository in this sandbox and nowhere else. The [Coder](agent-runtime.md#sysora-coder) calls `Sandbox::run` once per test run, with a fresh private copy of the working tree as the workspace, so a run cannot see the original repository, the other copies or the artifacts. Each run is cleaned up when it ends.

- **Tier.** The weakest tier a run may use is `--tier`, `namespace` by default. The sandbox refuses a weaker one and the Coder never lowers it. Where the host offers less, the tests cannot run, the base cannot be measured, and the job ends as not verifiable before any model is called. The `microvm` tier is not built and `--tier microvm` ends the same way.
- **Limits.** A test run has 300 seconds of wall time, 600 seconds of CPU time, 2 GiB of memory (`--test-memory`), 512 processes, 4 MiB of captured output and 512 MiB of temporary space, and no network. The environment holds only fixed variables (`NO_COLOR`, `PYTHONHASHSEED` and the test seed in `SYSORA_TEST_SEED`, `PYTHONDONTWRITEBYTECODE`, `CARGO_NET_OFFLINE`) and what the operator passes with `--env`.
- **Toolchains.** Nothing of the host is mounted beyond the system directories. A toolchain outside them is made readable with `--read-only PREFIX` and found with `--env PATH=...`, and Cargo needs `CARGO_HOME` and `RUSTUP_HOME` the same way. A test command that names `python` runs `python3` with `--program-alias python=python3`. A command that cannot be started is `not_runnable`, which the Coder never reads as a failing test.
- **The helper.** The command line calls itself as the helper (`sysora stage1` and `stage2`). The tests of the library use `sysora-coder-helper`, a small binary of the crate that calls `helper_main`.

`crates/coder/tests/safety.rs` checks the containment through the Coder's own executor, with a hostile test process that tries to write outside its tree, to append to the original repository by its absolute path, to connect to a listener that the test opened on the host's loopback interface, and to fork without end. On the development host (the tier `namespace`, the backend `native-namespaces`) the writes were refused, the original and the directory around it were byte-identical afterwards by file hashes taken outside the code under test, the listener received no connection, and the fork loop stopped before the limit of 48 processes. A real shell fork bomb ran until the wall time limit of 4 seconds (the run took about 4.1 seconds), and no process of it was left. The tests print the tier and the backend they ran on and skip with a message when the host has no tier at or above the one asked for or has no `python3`. Other hosts, kernels and the `bubblewrap` backend were **not verified** for the Coder.

## Binary size

Release builds of `sysora` (`lto = "thin"`, one codegen unit, symbols stripped) on the development host, with `cargo build --release -p sysora-cli --bin sysora`:

| Features | Size in bytes | Over the base |
| --- | --- | --- |
| none (the released configuration) | 4,507,944 | |
| `sandbox` | 5,008,032 | +500,088 |
| `code` (all seven grammars) | 13,215,880 | +8,707,936 |
| `mcp` (includes `code` and `sandbox`) | 14,327,560 | +9,819,616 |

The grammars are most of the cost. The size of each grammar alone was **not measured**: they come from the `lang-*` features of `sysora-code`, and the CLI enables all of them. A build for a smaller set needs a change to the CLI features. The base build does not contain any of these crates: `cargo tree -p sysora-cli -e normal` lists no `sysora-code`, `sysora-sandbox`, `sysora-mcp`, tree-sitter, Landlock or seccomp crate. The agent binary is unchanged by this feature work, and the host agent keeps its budget.
