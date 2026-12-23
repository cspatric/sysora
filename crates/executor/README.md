# sysora-executor

The execution plane of Sysora: typed remediation actions that run only after an
authority allowed them, that show what they would do before they do it, that read the
effect back afterwards and that can be undone when the effect was a reversible one.

Nothing here is on by default. The crate is not linked into the agent and an executor
needs three things from the operator before it moves a single byte: a state directory
with its own audit chain, an authority that says yes, and a catalog. With no policy file
the default authority denies everything.

## Catalog

| Action | Risk | Reversible | What it does |
| --- | --- | --- | --- |
| `cgroup.memory_high` | write-host | yes | writes `memory.high` of one cgroup; above it the kernel reclaims and throttles, it never kills |
| `cgroup.cpu_max` | write-host | yes | writes `cpu.max` of one cgroup (quota and period) |
| `cgroup.io_max` | write-host | yes | writes `io.max` limits of one cgroup for one `major:minor` device |
| `process.terminate` | privileged | no | sends `SIGTERM` to one process named by cgroup and start time |

`system.drop_caches` and every other action that needs a root shell or hits the whole host
are not in the catalog. The reasons are in the decision record of the executor.

Every action has typed, bounded parameters checked against a `sysora_tool` schema (unknown
parameters are refused), an idempotent plan that only reads, an apply step, a verification
that reads the effect back, and a rollback that restores the recorded previous value and
reads it back again.

## Authority

`Authority` answers one question for one request: allow, needs approval or deny. The
default implementation, `PolicyAuthority`, asks `sysora-policy` under the tool name
`action.<action>`, with the risk class of the action (`simulate` for a dry run), the
arguments as the operator typed them and the role of the requester. It can persist the
rate ledger of the policy next to the state of the executor so a restart does not reset
the limits.

When the authority cannot be reached or answers in a way that cannot be used, the executor
refuses and audits the refusal. An action that cannot be undone always needs a human
approval, even when the authority says allow. Approvals are bound to the hash of the
action, expire, and are single use: the nonce ledger is a file in the state directory.

Approvals are not signed by an operator identity in this version. The executor checks the
hash, the lifetime and the nonce, not who produced the approval.

## State

```text
<dir>/audit/          own hash-chained audit log, written before and after every step
<dir>/nonces.json     nonces of approvals that were used
<dir>/records/<id>    one file per applied change with the previous value for rollback
```

The directory is created with mode 0700 and every file with mode 0600.

## Bounds

- A control file is read up to 4 KiB; cgroup paths are at most 256 bytes and 12 levels, with plain names only and no symbolic link on the way.
- A plan has at most 8 changes; reasons written to the audit log are cut at 200 characters.
- `process.terminate` waits at most 10 s for the process to end.
- At most 1000 records are listed.

## Process identity

`process.terminate` never takes a name. The request carries the pid, the start time from
`/proc/<pid>/stat` and the cgroup. The executor checks all three, opens a pidfd, checks the
start time again and signals through the pidfd, so a pid that was reused in the meantime is
not touched. It refuses its own pid, pid 1, pid 2 and kernel threads.

## What is not verified

- Writes were tested against fake cgroup trees made of regular files; the effect of the
  real kernel files (rounding of `memory.high` to a page, a device line disappearing from
  `io.max` when all its limits are `max`) is handled but not exercised against a real
  cgroup in the tests.
- There is no remote authority. A Hub authority is a second implementation of the trait
  and is not part of this crate.
