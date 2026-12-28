# 0029. Typed read-only probes over a recording filesystem handle

- **Status:** Accepted
- **Date:** 2026-12-18
- **Deciders:** Project owner

## Context

Series say that something is wrong, not what is behind it. To look closer, the agent must read more of the kernel's files on demand: the status of one process, the pressure of one cgroup, who owns a socket, the tail of a log. That is also the part of the agent that a model could one day steer, so it must be impossible to use it to change the host, to run a program or to read without a bound. [Milestone M9](../roadmap.md) asks for typed, budgeted, read-only probes with provenance.

## Decision

We will add the crate `sysora-probes` (layer L3) with sixteen typed probes behind one `Runner`.

- Every probe reads through `HostFs`, a handle with exactly five operations: read a file, list a directory, read a link, stat, and read the tail of a file. There is no operation that writes, creates, removes, renames, connects or executes. `ALLOWED_OPERATIONS` lists them, each call is recorded, and a test scans the source of the crate for any other filesystem or process call.
- A probe is described by a `ProbeSpec`: a name, a cost class (C0 to C3), a risk class (`ReadOnly` or `ReadOnlySensitive`), a time budget of at most 250 ms and a limit on the output bytes. A probe in the sensitive class runs only when the operator allowed it.
- A request is a closed, serializable enum. Process probes carry the pid and the start time, and a cgroup probe carries a path that is validated, so a request cannot point outside the cgroup tree. No request carries a command line, and a model cannot produce one.
- A result has one of five states: observed, denied, absent, raced and truncated. A missing file, a permission error and a process that exited or was replaced during the read are explicit states, never a zero. Process probes check the identity of the process before and after the read and answer raced when it changed.
- Output is bounded in bytes and in time, and every result carries its provenance: the probe, the files it read, the host time, the elapsed time and the bytes.

## Alternatives considered

- **Let probes use `std::fs` directly.** Rejected: nothing would stop a later probe from writing, and the test of the "no write path" claim would need to inspect every probe, not one handle.
- **A generic "read this path" tool.** Rejected: it hands the choice of path to whoever builds the request, and typed probes with a closed schema are what a grant can describe.
- **Shell commands such as `ss` or `lsof`.** Rejected: running a program from a string is excluded by [the security rules](../security.md), and parsing their output adds failure modes.

## Consequences

- **Positive:** the read-only promise is a property of one small module that has a test, probes are hermetic in tests because the handle can be rooted in a fixture tree, and the states let a caller tell "denied" from "not there".
- **Negative:** a typed probe needs code for each new question. The cost classes are assigned by the author, and the real cost was measured only on one loaded development machine: reading `smaps_rollup` of one large process took about 12 ms there, and the descriptor and socket probes grow with the number of descriptors and sockets.
- **Follow-ups:** the probes are not yet exposed to a model or through an MCP server, they are not measured on a production host, and the identity check cannot rule out a pid reuse that happens between two reads inside the window of a single read.
