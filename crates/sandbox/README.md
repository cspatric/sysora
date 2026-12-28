# sysora-sandbox

Confined execution of untrusted commands with honest isolation tiers, built without `unsafe` code. Full description in `docs/sandbox.md`.

## Backends and tiers

| Backend | Tier | What it does |
| --- | --- | --- |
| `native-namespaces` | namespace | user, mount, pid, network, ipc and uts namespaces, a tmpfs root with read-only system directories and a writable workspace, `pivot_root`, Landlock, a seccomp allowlist, `no_new_privs`, capabilities dropped, rlimits |
| `bubblewrap` | namespace | the same intent through a fixed `bwrap` argument vector built from typed settings, the same seccomp program, rlimits |
| `native-process` | process | Landlock, seccomp, `no_new_privs`, rlimits and a private temporary directory, with no namespaces |
| `container` | namespace | builds a rootless `podman` command line only, it is not run here |
| `microvm` | microvm | not implemented, always reported unavailable |

`Sandbox::detect` runs a real end-to-end self test per backend and reports `available` with what was enforced or `unavailable` with the reason. `Sandbox::run` refuses to run when the best available tier is below the tier the caller requires, and never falls back silently.

Every run returns a structured `RunResult`: command, backend, tier, exit state (exit code, signal or timeout), duration, head and tail of stdout and stderr with an explicit omitted-bytes marker, CPU time and peak memory, cgroup usage when a delegated cgroup exists, and the list of enforcement items with their state.

The helper runs as a re-executed program (`sysora-sandbox-helper` or any binary that calls `helper_main`), because forking and `pre_exec` need `unsafe` code.
