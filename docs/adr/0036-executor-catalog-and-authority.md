# 0036. The executor's first catalog is four actions that need no root shell, behind an Authority

- **Status:** Accepted
- **Date:** 2026-12-18
- **Deciders:** Project owner

## Context

[ADR 0014](0014-reasoning-separate-from-execution.md) wants an executor with a closed list of dependencies, a catalog that starts empty and approvals bound to the action. [ADR 0018](0018-operator-authority-in-a-policy-file.md) says that the operating system sets what the executor can do and the policy only decides whether it may.

## Decision

1. **A separate crate with a checked dependency closure.** It has no model, provider, HTTP or harness code, and a test reads `cargo metadata` and compares the closure with a list.
2. **The first catalog has four actions**, chosen because they work without a root shell and most of them can be undone:
   - `cgroup.memory_high` writes `memory.high`: the kernel reclaims and throttles, it never kills.
   - `cgroup.cpu_max` writes `cpu.max`.
   - `cgroup.io_max` writes `io.max` for one device.
   - `process.terminate` sends `SIGTERM` to a process named by cgroup, pid and start time, through a pidfd.
3. **Rejected:** `system.drop_caches`, because the kernel documents it as a debugging aid that costs every workload on the host and it needs root, and any action that takes a command line, a process name or a path from a model.
4. **Every action has** bounded typed parameters, an idempotent plan that only reads, an apply step, a verification that reads the effect back and a rollback that restores the recorded previous value and reads it back. A failed verification of a reversible action is rolled back at once.
5. **The terminate action is irreversible**, so it always needs an approval, whatever the authority says. It checks the identity before and after the pidfd is open, and refuses its own pid, pid 1, pid 2 and kernel threads.
6. **An `Authority` decides**: allow, needs approval or deny. The default asks the local policy engine under the name `action.<name>`, with the risk class of the action (`simulate` for a dry run). A Hub authority is another implementation and is not built. An authority that cannot be reached or answers badly is a refusal, and the executor never falls back to something more permissive.
7. **State is private and audited.** The executor has its own audit chain written before and after each step, a nonce ledger, a record of every change with the previous value, and optionally the rate ledger of the policy.
8. **Rollback needs the authority too.** A rollback may proceed when the authority asks for an approval, because it undoes a change that was already approved, but a denial or an unreachable authority stops it.

## Consequences

- **Positive:** nothing moves without a policy, a dry run shows the exact change, and the effect is read back.
- **Negative:** `memory.high` is rounded to a page by the kernel and the verification allows for it. The tests use fake cgroup trees made of regular files and real child processes. They do not write real cgroup files, and a regular file does not replace one device line of `io.max` the way the kernel does. An approval is bound to the action hash and expiry but not signed by an operator identity.
- **Not built:** a Hub authority, actions that need a privileged helper, and a catalog that an operator extends.
