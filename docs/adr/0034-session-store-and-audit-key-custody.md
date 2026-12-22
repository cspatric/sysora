# 0034. Sessions are append-only logs and the audit log is a keyed chain whose key the host cannot read back

- **Status:** Accepted
- **Date:** 2026-12-18
- **Deciders:** Project owner

## Context

A harness that calls tools for a model must survive a crash without repeating a change or losing what it learned, and every step that matters must leave a record that a later reader can trust. [ADR 0014](0014-reasoning-separate-from-execution.md) asks for an audit trail with the hash of the policy behind each decision. It does not say how the trail is protected, nor how a session is stored. Two threats shape the answer: a process that is steered by model output and tries to rewrite its own history, and a host that is taken over after the fact.

## Decision

1. **A session is an append-only JSON Lines log**, one directory per session under the sessions directory, mode 0700, log mode 0600. The state of a session is always rebuilt by replaying the log. A last line that was not completed is dropped and the file is cut back to the last whole line. A damaged line in the middle refuses the session, because a silent skip could replay a change. The log is limited to 32 MiB and each entry to 256 KiB.
2. **A call that changes state and has no recorded outcome is never run again.** If the process stops between `tool_started` and `tool_done` of a tool that is not idempotent, the outcome is recorded as unknown and the session is escalated to a person. A read tool is run again.
3. **Cancellation has a second path.** A cancel marker file in the session directory stops a session from another process. The loop looks for it while it waits for a model or a tool, so a model or tool that ignores its token is abandoned on its own thread and the loop returns within the polling interval.
4. **Pending approvals are entries in the log.** A session that waits for a person survives a restart. Approvals are bound to the hash of the action, expire within 24 hours and are single use, and the used nonces are kept in a private file next to the sessions.
5. **The audit log is a chain of entries with a keyed tag.** The tag of entry n is `HMAC-SHA256(K_n, 0x01 | length of chain id | chain id | entry)`, and the key moves forward with `K_{n+1} = HMAC(K_n, 0x02)`. The root key is returned once, by `sysora audit init`, and the host keeps only the current key in the chain state. An attacker who takes the host cannot forge entries that came before the moment of the takeover, and a verifier with the root key can check the whole chain.
6. **Audit never records arguments.** An entry holds a digest of them, their names and their provenance. Free text from a tool or a model enters only as an excerpt of at most 256 bytes with secrets scrubbed.
7. **A failed audit write stops the run.** The intent of a step is written before the step is taken, so a step is never taken without a record of it.

## Alternatives considered

- **A SQL database for sessions.** Not chosen. It adds a dependency and a second failure mode, and a log replays as one thing.
- **A public-key signature on every entry.** Not chosen for the first version. It needs a signing key that the host can use, which is the same exposure, and its cost per entry is higher on a small host.
- **Rewriting the log on resume.** Rejected. The log is the record of what happened.

## Consequences

- **Positive:** a crash at any point of the log leaves a session that resumes, and the test suite injects a failure and a torn write at every entry of a run. Rewriting the past needs the root key.
- **Negative:** the tag is symmetric, so whoever holds the root key can also forge. Cutting the end of the chain off is not detected without an external anchor, such as the head file that `sysora audit verify` can compare. With `SyncMode::Always` an entry costs three fsyncs.
- **Not built:** signing of approvals by an operator identity, a sub-agent API, a content-addressed store of large results (the log holds them, bounded), and streaming responses.
