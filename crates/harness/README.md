# sysora-harness

The loop that lets a language model investigate a host through typed tools, with every limit and every decision made in code that reads no model text.

The crate implements the session and verification parts of [ADR 0013](../../docs/adr/0013-host-and-intelligence-planes.md) and [ADR 0014](../../docs/adr/0014-reasoning-separate-from-execution.md), and the session store of [ADR 0034](../../docs/adr/0034-session-store-and-audit-key-custody.md). It owns a small `LanguageModel` trait and depends on no provider crate, so a provider is a separate adapter that nothing here knows about.

## What it does

- **Runs a bounded loop.** One step asks the model for a reply, runs the calls it asked for through the tool registry and the policy engine, and appends the results. Budgets on steps, tool calls, tokens, wall time and tool cost are checked before each step and each call. At most 8 calls are taken from one reply. A call repeated four times with the same arguments ends the session in an escalation.
- **Keeps a session as an append-only log.** Each entry is one JSON line in `log.jsonl` under the session directory, capped at 32 MiB, and an entry is capped at 256 KiB. Replaying the log rebuilds the state. A torn last line is cut off. A damaged line in the middle marks the session as damaged and nothing runs on it.
- **Survives a crash.** A call that changes state and that has a start entry but no result is recorded as `Unknown` on resume, and the session escalates to the operator instead of running it again. A call that only reads is run again.
- **Waits for approvals outside the process.** A call that the policy marks as needing approval is stored as a pending approval with its action hash and an expiry of one hour. The approval is bound to that hash and used once, through a nonce ledger kept next to the sessions. It is not signed by the operator's identity.
- **Marks what came from outside.** The free-text parts of a tool result are marked as tainted. An argument that repeats a tainted text gets the provenance `untrusted`, so the policy can refuse it.
- **Keeps the context small.** Old results are replaced by a line with their call id and evidence references, except for the last four. The model can ask for one back with the reserved `recall` tool.
- **Verifies before it says done.** The reserved `finish` tool takes an answer, citations and claims. The verifier accepts the answer only if its citations were observed in this session, if each claim holds against the recorded evidence, and if read-only probes that it re-runs as the `verifier` role agree. A failed verification goes back to the model twice and then escalates.
- **Records everything it does** in the keyed audit chain of [`sysora-audit`](../audit/README.md). Arguments are recorded as a digest, names and provenance, never as values.
- **Lets a test break it.** A `Failpoint` can fail or tear any write to the log, which is how the crash tests run.

## Reserved tools

`plan`, `recall` and `finish` are handled by the harness and cannot be registered by a caller.

## Provider-safe tool names

Registered tools are named `family.action`, and hosted providers accept only letters, digits, `_` and `-` in a tool name. `wire_tool_name` turns each `.` into `__`, and `WireNames` decodes a name that comes back against the tools of that request, so a model bridge never invents a tool name. A name that is not in the request is passed on unchanged and the harness refuses it as an unknown tool. If two tools would share one wire name, `WireNames::ambiguity` reports it and nothing is decoded for that name.

## What it does not do

- It has no provider, no streaming and no sub-agents. The command line cannot call a model in this build, and `sysora session resume` only applies approvals and runs the calls that were approved.
- It stores no results outside the log. There is no content-addressed artifact store.
- Taint tracking is a heuristic over free text. It finds a payload that a tool returned and that the model repeated verbatim. It does not find a paraphrase.
- The injection corpus in `tests/data/injection_v1.json` measures containment, not detection. It shows that an obedient model cannot make a refused tool run. It says nothing about how often a real model obeys.
- Rate counters are kept in memory. Grants are not persisted, so a resumed session needs the grant again.

## Using it

```text
let harness = Harness::new(registry, engine, model, audit, store, clock, config);
harness.start("session-1", "why is the host slow?")?;
let outcome = harness.run("session-1", &CancelToken::new())?;
```

`model` is anything that implements `LanguageModel`; the types of `config` and `store` are in the API documentation.
