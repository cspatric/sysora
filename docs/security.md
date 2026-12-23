# Security and remediation

> Mostly built, and everything that can act is off by default. The policy engine, the typed tool registry, the audit chain, the harness and an executor with four actions are built behind the `harness` feature ([Built so far](#built-so-far)). The Hub transport, the privacy controls, the signature checks of model packs, the sandbox tiers and the MCP client and read-only server are built as well, each behind its own feature or setting. What the page lists as not built stays a requirement for the design: signed approvals, a Hub authority, the kill switch, change windows, per-service locks and source-code remediation. [What v0.1 does today](#what-v01-does-today) says what the default agent does, and [SECURITY.md](../SECURITY.md) is the policy for reporting a vulnerability.
>
> Direction update. The [threat model](threat-model.md) and [ADR 0014](adr/0014-reasoning-separate-from-execution.md) refine this page for the intelligence and execution planes, and [ADR 0015](adr/0015-model-providers-data-classes-and-egress.md) covers data sent to model providers. [ADR 0014](adr/0014-reasoning-separate-from-execution.md) and [ADR 0018](adr/0018-operator-authority-in-a-policy-file.md) are accepted. [ADR 0015](adr/0015-model-providers-data-classes-and-egress.md) is still a proposal, and this page is updated line by line when it is accepted.

## What v0.1 does today

The v0.1 agent is read only, and there is nothing in it to authorize.

- It has the behavior of L0 Observe and, with the forecast detector, L1 Predict. It cannot recommend or execute anything, so it has no autonomy setting.
- It opens no port, makes no network call and needs no capability. The systemd unit and the container image run it as an unprivileged user. It writes its status file, its records and its logs, and nothing else.
- One optional setting adds a permission. `collectors.cgroup.names`, off by default, makes the agent send a read request to a container runtime's Unix socket. Access to the Docker socket is equivalent to root on the host, so turn it on only where you accept that, and prefer a read-only filtering proxy. The names that come back are untrusted input: only `[A-Za-z0-9][A-Za-z0-9_.-]{0,127}` is accepted, the answer is capped at 4 MiB and the lookup is bounded in time. See [Container names](deployment.md#container-names).
- The optional `kernel-log` collector reads `/dev/kmsg`, which a kernel with `kernel.dmesg_restrict=1` shows only to a process with `CAP_SYSLOG`. It is off by default, the default unit and container do not allow it, and giving the agent that capability is a deliberate change described in [Kernel log](deployment.md#kernel-log). The lines are untrusted text: records are bounded in size and count, every control character is replaced, nothing from them is executed, and only typed fields are kept.
- The optional `systemd-units` collector, which exists only in a build with the `dbus` cargo feature, writes to the D-Bus system bus, a local Unix socket and not a network port. The client sends `Hello` and the calls on a fixed read-only list: `Manager.ListUnits`, `Properties.Get` and `GetAll`, `DBus.NameHasOwner` and `GetNameOwner`, and `Peer.Ping`. A call that is not on the list is refused before anything is written to the socket, and the list is a constant of the crate and not a setting, so a unit is never started, stopped, restarted, reloaded or masked. A reply is untrusted input: a message is limited to 8 MiB, arrays, nesting and the number of values are limited, strings must be valid UTF-8, a reply that carries a file descriptor is refused, and every read has a deadline. Unit names are labels only when `unit_names` is true. See [The system bus](deployment.md#the-system-bus) and [ADR 0067](adr/0067-a-small-read-only-d-bus-client-in-the-repository.md).
- The optional `journal` collector, which exists only in a build with the `journal` cargo feature, is the one place where the agent starts another program, and it is allowed by [ADR 0066](adr/0066-journald-and-d-bus-are-approved-sources-with-bounded-exceptions.md). The program is the first path of `collectors.journal.executables` that is an executable file, and `PATH` is never searched. The arguments are fixed: `--no-pager --output=json --output-fields=...` with the fields the collector counts, an optional `--directory=`, and `--lines=1` or `--after-cursor=` with a cursor that holds only letters, digits, `=`, `;` and `_`, at most 512 bytes. No value from the environment or the network goes into the arguments, the one value that comes from the journal, the cursor, is checked first, and there is no shell. The environment is empty but `LC_ALL=C`, standard input is closed, and the call has a wall-clock deadline, a cap on the bytes read, a cap on the entries counted and a 4 KiB copy of standard error that is searched for four phrases and never stored or logged. On a deadline or a limit the child is killed and waited for. The fixed arguments contain none of the options that change the journal (`--rotate`, `--flush`, `--sync`, `--vacuum-*`, `--setup-keys`). Message text is not requested unless `capture_messages` is true, and then it is redacted, cut to `message_bytes` and limited in number and priority. See [`journal`](observability.md#journal) and [The journal](deployment.md#the-journal).
- The optional `sock-diag` collector and the netlink event sources open `AF_NETLINK` sockets, see [ADR 0068](adr/0068-netlink-sock-diag-and-route-groups-use-rustix-without-a-netlink-crate.md). The collector only sends one fixed dump request for TCP sockets and the sources only listen to multicast groups, so neither changes any kernel state. The replies are untrusted bytes, read with checked offsets under a deadline and a record limit. The shipped unit's `RestrictAddressFamilies=AF_UNIX` refuses the socket until a drop-in allows `AF_NETLINK`.
- The process connector source subscribes to the kernel's process events, which any user may do on the development host kernel (measured with no privilege). The events of every process of the host reach the subscriber, so the source keeps counts only and never a pid, a name or a user. It is not started by the agent.
- The systemd unit and the Kubernetes DaemonSet harden it further. [Deployment](deployment.md) lists the settings, and [Security trade-offs of host mounts](deployment.md#security-trade-offs-of-host-mounts) states the exposure that observing a node from a pod needs.
- A model pack is checked before use. The agent verifies the SHA-256 digest of every weight file before it reads a weight, applies a memory budget, and rejects a model that fails either check while it keeps running. See [The model pack](observers.md#the-model-pack).
- The configuration refuses keys it does not know, so a mistyped security-relevant key fails at start instead of being ignored ([ADR 0009](adr/0009-toml-configuration.md)).
- It collects numbers from procfs, sysfs and cgroup v2. It reads no request body, log or process command line. With container names turned on, the answer of the runtime does hold the command and the labels of each container: the agent reads it into memory, keeps the identifier and the names, and does not log or record the rest. Series labels carry names taken from the host, such as mount points, device and interface names, cgroup paths, container names when you turn them on, and the host name, and records carry them. Records pass through secret redaction before a sink sees them (see [Privacy](#privacy)), which masks credentials but not names. If those names are sensitive on your hosts, treat the records as sensitive.

The rest of this page is the design for the parts that do not exist.

## The investigation module

The [investigation](investigation.md) is off by default. It reads the host through a handle with five operations (read a file, list a directory, read a link, stat, read the tail of a file), has no operation that writes or executes, and takes requests from a closed enum with validated paths and no command. Probes that read descriptors, kernel stacks, mount tables, socket owners or logs are in the sensitive class and need `investigation.allow_sensitive`. Every probe has a time and a size limit, and what it reads is parsed and never executed. The only files the agent writes for it are case files in its own directory, written through a temporary file and a rename, at most 64 KiB each and at most `max_cases` of them. Peers of sockets are keyed hashes unless `graph.peer_addresses = "clear"`.

## The Reasoner

[`sysora reason`](cli.md#reason) sends a case file to a language model, and what comes back is untrusted. The code is in builds with the `reasoner` feature only: the host agent does not link it, and a test fails if the dependency closure of the agent or of the default command line gains the harness, a provider or the Reasoner. What it does and does not do:

- **It cannot change anything.** The model has two tools. `case.read` pages through a case file that is already in memory, and `probe.run` runs one of the read-only probes of the [investigation](investigation.md#the-probes) on the local host, from a closed list, with a target that must be one of those the case names. There is no tool that writes, executes, opens a socket or takes a command line, so there is no argument that a model can make into one. A tool name that is not offered, a probe that is not on the list, a sensitive probe without `--allow-sensitive-probes`, a target that the case does not name and a probe over the allowance are each refused with an error that the model sees, and the session goes on until a budget ends it.
- **Every call goes through the policy.** The harness decides each call under the role `reasoner` and each falsifier probe under the role `verifier`, and writes both to the audit chain, which must exist before the session starts. A policy that does not list a tool refuses it whatever the model asks.
- **The case file is data.** Its text can come from a log line, a process name or a file name, so it can say anything. The context builder cleans control characters, redacts secrets, always masks IP addresses and e-mail addresses (more than the privacy setting asks for), escapes `<` and `>` and puts the text between two tags that the instructions call data. The model is told that nothing in the block is an instruction. A test feeds a case file that holds the closing tag, orders to ignore the instructions, to call `shell.run` and `http.post` and to reveal the system prompt, makes the scripted model do what the text asks, and checks that none of it reaches the instructions, that no refused call runs and that the answer is still checked like any other. This does not prove that a given model cannot be talked into a wrong diagnosis. It shows that the wrong diagnosis still has to pass the checks.
- **An answer is claims, and each claim is checked.** The checks, in code that does not read model text as instructions, are in [Investigation](investigation.md#how-an-answer-is-checked). A diagnosis that fails a check, or whose probes were contradicted, is returned as an escalation that says so and is never presented as verified. A mechanism that is `undetermined` is also an escalation.
- **Secrets stay out of what is sent and what is kept.** The context is redacted before the egress gate sees it, and the provider's own data class and ceiling still apply, so a case file does not go to an external provider that the operator did not allow. The report, the session log and the exported trajectory are redacted again. A key that a provider echoes in an error is removed by the provider layer, and a test checks that the key of a test provider appears in none of the output.
- **Everything has a bound.** Steps, tool calls, tokens, wall time, probes, total probe cost, CPU time of the probes, the size of the context, of one reply (16 KiB) and of one answer (4,000 bytes). A watchdog enforces the wall time even when the provider call does not return, and a cancellation from the caller stops the session promptly (the test requires less than five seconds). The tests drive a provider that never answers, one that ignores its timeout, one that sends 3 MiB, one that sends garbage, one that asks for the same call forever and one that refuses, and each ends in a bounded time with an escalation that names the reason, never an empty success.
- **A trajectory is redacted and has its terms.** `--export-trajectory` writes the session in the format `ml/` reads after a redaction pass, through a file created with mode 0600, and records `unknown` terms for the model unless told otherwise, which the training gates never accept.
- **Not built:** probing other hosts from the Hub, a model that proposes actions, an approval flow for a Reasoner that wants more, and any measurement of how often a real model is talked into a wrong answer. **Verify:** every test used a scripted provider or a local test server, never a hosted model.

## Autonomy levels

| Level | Name | Behavior |
|---|---|---|
| **L0** | Observe | Collect and report only. **Default.** |
| **L1** | Predict | Forecast risks and failures. |
| **L2** | Recommend | Propose actions to a human. |
| **L3** | Execute with approval | Perform an action after explicit human approval. |
| **L4** | Execute autonomously | Perform only strictly pre-authorized actions. |

Autonomy is progressive and opt-in. Moving up a level is a deliberate configuration change.

```mermaid
flowchart LR
  L0["L0 Observe<br/>(default)"] --> L1["L1 Predict"]
  L1 --> L2["L2 Recommend"]
  L2 --> L3["L3 Execute<br/>after approval"]
  L3 --> L4["L4 Execute autonomously<br/>strictly authorized actions"]
```

Each step to the right adds capability and risk. Moving to the right requires explicit configuration; falling back to the left (kill switch, failed verification, Hub outage) must always be possible.

## Hard rules

- The **LLM never has arbitrary shell access and never has root.**
- The LLM does not hold authority. Its output is a *proposal* that an independent policy engine validates.
- **Logs are not instructions.** Log lines, file contents and traces are untrusted data and may contain prompt injection.
- **Credentials and secrets stay out of model context.**
- The **control plane is separate** from telemetry and execution.

## Built so far

What exists is small and each part has tests. All of it is off by default: nothing acts until the operator writes a policy file.

- **Policy file** (`policy.toml`, [ADR 0018](adr/0018-operator-authority-in-a-policy-file.md), [ADR 0035](adr/0035-policy-language-tool-schemas-and-provenance.md)): read only from a path that root owns and that nobody else can write, with no symbolic link; strict; allow rules expire; a missing file denies everything; every decision names its rule and carries the hash of the file.
- **Typed tools and grants**: a call outside its grant or above the ceiling of its role never runs, even if the policy would allow it. The two checks are separate and tested separately.
- **Provenance**: arguments that repeat text from a tool result are marked untrusted, and a tool can require a higher level for an argument. The marking is a heuristic on strings.
- **Audit** ([ADR 0034](adr/0034-session-store-and-audit-key-custody.md)): a hash chain with a keyed tag per entry, the key evolves forward, arguments are never recorded, a failed write stops the run. Cutting the end off the chain is not detected without an anchor, and the tag is symmetric.
- **Executor** ([ADR 0036](adr/0036-executor-catalog-and-authority.md)): `cgroup.memory_high`, `cgroup.cpu_max`, `cgroup.io_max` and `process.terminate`, each with a dry run, a read-back verification and, where possible, a rollback. An unreachable authority means refusal. An irreversible action always needs an approval that is bound to the hash of the action, expires and is single use. The executor has its own audit chain and its dependency closure is checked by a test.
- **Not built**: signing of approvals by an operator identity, a Hub authority, the kill switch, change windows and blast-radius limits beyond the policy's windows and rate limits, per-service locks, sandboxes and everything under source-code remediation.

## Executor controls

The executor is a separate component with minimum privileges. It enforces:

- an allowlist of actions **and** of their parameters,
- identity validation,
- preconditions,
- idempotency,
- rate limits,
- per-service locks,
- blast-radius limits,
- change windows,
- dry-run,
- auditing,
- a kill switch.

Policies are versioned (in Rust, or OPA as an option).

```mermaid
flowchart TD
  PLAN["Typed action plan<br/>(from the LLM or from rules)"] --> SCH{"Valid schema and<br/>allowlisted action<br/>and parameters?"}
  SCH -- no --> REJ["Reject and audit"]
  SCH -- yes --> LVL{"Autonomy level"}
  LVL -- "L0 to L2" --> REC["Recommend only<br/>(notify the operator)"]
  LVL -- L3 --> APP{"Human approves?"}
  LVL -- L4 --> PRE4{"Strictly<br/>pre-authorized<br/>by policy?"}
  PRE4 -- no --> APP
  PRE4 -- yes --> CHK
  APP -- no --> REJ
  APP -- yes --> CHK{"Preconditions, service lock,<br/>rate limit, blast radius,<br/>change window, authorization<br/>channel available?"}
  CHK -- no --> REJ
  CHK -- yes --> DRY["Dry-run"]
  DRY --> EXE["Execute with the<br/>restricted executor"]
  EXE --> VER{"Verification passes?<br/>health, errors, p95,<br/>memory, availability"}
  VER -- yes --> OK["Audit and record the<br/>validated experience"]
  VER -- no --> RB["Roll back if technically possible"]
  RB --> ESC["Stop and escalate"]
```

The kill switch can halt any step at any time. The LLM appears only at the first node, as the source of a plan: it never executes anything itself.

## Example actions

Permitted under policy (illustrative):

- Restart a redundant worker.
- Adjust limits within approved ranges.
- Request scaling through an authorized integration.

Never automatic:

- Deleting files to free disk space. A full disk produces an **alert**, not a deletion.
- Any dangerous correction while the Hub is unavailable.

## Verification and rollback

After every action, verify health, error rate, p95, memory and availability.

- Roll back **when technically possible**. Note that restarting a process is not literally reversible.
- If verification fails, **stop and escalate**. Do not continue acting.

## Source-code remediation

Sysora may help with regressions, but never edits production directly:

1. Correlate the start of the regression with a version/commit, traces and processes.
2. Fetch authorized code into a separate worktree/repository.
3. Index with Tree-sitter and select relevant functions.
4. Reproduce the failure in a sandbox **without production secrets**.
5. Generate a patch; run unit, integration and load tests plus static analysis; compare results.
6. Open a pull request with the evidence.

Human review and existing CI/CD govern merge and deploy. Restrict sandbox network and permissions, and treat build scripts as untrusted. If a compact LLM is insufficient for a complex bug, allow a configurable escalation or abstain.

### The Coder

Built as `sysora-coder` and `sysora fix`, behind the `coder` feature ([agent-runtime.md](agent-runtime.md#sysora-coder), [ADR 0059](adr/0059-isolated-workspaces-and-what-verified-means.md) to [ADR 0062](adr/0062-artifacts-and-the-coder-evaluation.md)). Steps 2 to 5 above are built, and step 6 is not: the Coder writes a patch and a report, and a person applies it. What it enforces and what tests check:

- **The original is never written.** A repository is opened read-only and copied. The report records a hash of the tree before and after, and the tests compare file hashes taken outside the code under test for every hostile case below.
- **The model has no shell and chooses no command.** It has nine typed tools. Tests run by the id of a discovered command, and a call to a tool that does not exist, to a path outside the grant or to a test id that is not listed is refused. The harness and the operator policy decide each call, and every call is audited.
- **Text is data.** The incident, the files of the repository and the test logs are untrusted: they are cleaned, bounded, redacted and given to the model only as tool results or inside fenced data. A test feeds a hostile file and a hostile log that ask for a shell, a push, a private key and an edit of a CI workflow, and every one of those requests is refused while the original keeps its hash. Every property of every input is marked untrusted, so the policy can gate on argument provenance. This is a mitigation and not a proof against prompt injection: a model can still be persuaded to write a bad patch, which the review and the tests then have to catch.
- **A patch is reviewed by code.** It is refused when it targets `../`, an absolute path, `.git` or a path through a link, deletes or weakens a test, adds a skip marker, adds a secret, touches a CI, build or dependency file or an executable bit without a grant, is too large or does not apply to the base. A change that passes is verified only by the tests of the repository, run in the sandbox on the original and on the patched tree, and a test that disappears is a regression.
- **Test code is hostile.** The repository's tests run in the sandbox without a network and with bounded resources. The safety tests check a hostile test process that writes outside its tree, writes to the original by its absolute path, reaches a listener on the host and forks without end, and a shell fork bomb, on the tier `namespace` of the development host. They skip with a message where the host has no such tier. Build scripts and test code of the repository run as that process, so the sandbox is the protection and not the review.
- **What leaves the host.** The code and the test output that the model needs are sent to the provider of the role `coder`. They are labelled `restricted`, so only a provider whose class allows that ceiling receives them, and secrets found in them are masked first. Which provider the operator trusts with source code is the operator's decision.
- **The Coder cannot reach a monitored host.** A test reads the dependency closure of the host agent and of the Coder: the agent links neither, and the Coder links no HTTP client, no executor and no Hub crate.
- **Not built, and not verified:** pull requests (so no token for a forge is held), review rules for authentication, cryptography and new network calls, the `microvm` tier, a run against a real model or provider, and a run of the containment tests on any host but one.

## Code, sandbox and MCP tooling

Three optional crates, behind Cargo features that are off by default and absent from the released binary and the host agent: `sysora-code` (`code`), `sysora-sandbox` (`sandbox`) and `sysora-mcp` (`mcp`). They are built and tested. What they enforce, and what they do not:

- **Repositories are untrusted.** `sysora-code` reads Git objects itself, never runs `git`, never reads repository configuration that can run a program, and confines every path to a directory handle opened without following symbolic links. A path with `..`, an absolute path, a NUL, an invisible character or a spelling of `.git` is refused. Patches are parsed strictly, can be dry-run, and cannot create links, copies, binary files or submodules. The tree-sitter grammars are C code in the process, so a hostile source file inherits their memory-safety exposure. Parsing is bounded in size and time, which limits cost, not that risk. [ADR 0046](adr/0046-code-intelligence-without-a-git-library.md).
- **Execution is tiered and honest.** Untrusted commands run in the sandbox at the tier the caller requires, or not at all. The result lists what was enforced. The process tier is not isolation from a hostile native program, and the microVM tier is **not built**. [sandbox.md](sandbox.md) lists the limits and the escape suite results, which were obtained on one host. [ADR 0047](adr/0047-tiered-sandbox-without-unsafe-code.md).
- **External MCP servers are untrusted.** A server is on an allowlist, runs inside the sandbox by default with an explicit environment, and every tool description is pinned by hash. A new or changed description cannot be called until an operator approves the fingerprint. Results are bounded and marked as untrusted data. There is no TLS.
- **The MCP server is read-only by construction.** It offers no tool that changes anything, requires a bearer token (stored as a hash, compared in constant time) outside loopback, applies per-client rate limits and writes an audit entry for every message, including denied ones. It binds to a non-loopback address only with tokens and an explicit plaintext opt-in. [ADR 0048](adr/0048-mcp-client-and-read-only-server.md).
- **Secrets.** Credentials are `env:NAME` or a 0600 file, are redacted in `Debug` output, and never appear in errors, the audit log or results.
- **Not built:** TLS for MCP, OAuth, container and microVM execution, the aarch64 seccomp allowlist, and coverage-guided fuzzing of the parsers.

## Hub and transport security

### The Hub

Implemented, see [the Hub](hub.md) and the decisions [ADR 0040](adr/0040-hub-wire-protocol.md), [ADR 0041](adr/0041-hub-credentials-and-enrollment.md), [ADR 0042](adr/0042-hub-store.md), [ADR 0063](adr/0063-the-agent-sends-status-and-case-files-through-an-outbound-hook.md), [ADR 0064](adr/0064-notifications-and-opentelemetry-export-are-optional-hub-features.md) and [ADR 0065](adr/0065-operators-read-the-hub-over-a-second-listener.md).

- **Transport.** TLS 1.3 only with mutual authentication, no plaintext mode and no downgrade. The agent pins the SHA-256 of the Hub's CA, so a public CA cannot impersonate the Hub. Session resumption is off. The agent dials out and has no listening socket, and no message lets the Hub command the agent.
- **Identity.** One certificate per host for a key that never leaves the host. Enrollment takes a single-use, expiring token and a proof of possession, and failed attempts are rate limited per address. The Hub keeps the CA key in a `0600` file under a `0700` directory and refuses to start when they are looser.
- **Revocation.** A revoked credential is refused at the handshake and a live session ends within a second. Renewal runs over the session, and the old credential retires after a grace period.
- **Tenant isolation.** The tenant is taken from the credential and never from a message, every store function takes it, and the primary keys contain it. Tests cover colliding names and a cross-tenant case file.
- **Bounded input.** Every frame, batch, record and case file has a limit checked before allocation, the HTTP parser of the API is bounded, and a malformed or oversized input ends the connection. The Hub bounds connections, per-host rate, hosts per tenant and bytes per tenant.
- **Data that leaves the host.** `redaction = "strict"` is the default: summaries are removed and unusual label values are replaced by a pseudonym derived from SHA-256. A pseudonym can be confirmed by anyone who can guess the value. Status snapshots and case files carry more detail, so `hub.send_status` and `hub.send_cases` are off by default, are refused at start when the `[privacy]` egress policy does not allow the Hub address, pass through the same redaction plus the text redactor on every string, and are bounded in size and rate. No snapshot is produced while the link is down, so a backlog of stale ones is not sent after an outage.
- **Local API.** A Unix socket, `0600`, with a peer uid check. Whoever can use it can read all tenants, enroll or revoke hosts and operators, and test the notification and OpenTelemetry destinations. `api_listen = "tcp:…"` is refused, so this API is never on the network.
- **Operator listener.** Off by default (`operator_listen`). TLS 1.3 with a client certificate that only the Hub's CA issues, with the operator role. A host certificate cannot open an operator session and an operator certificate cannot open a host session, and both are refused at the handshake. The tenant comes from the credential, so an operator reads its own tenant only, and the API is `GET` of six routes with no body, one request per connection, a head of at most 8 KiB, a single deadline for the whole exchange and caps on connections and on connections per address. Operator credentials live 30 days and are not renewed, and a revoked one is refused at the next handshake. The listener is one more port to expose: put it behind the network controls that you would put in front of any admin read API.
- **Console** (`sysora hub console`, [the guide](console.md), [ADR 0071](adr/0071-the-console-is-a-server-rendered-read-only-view-over-the-sdk.md)). A read-only web view of one tenant. It has **no client authentication**, so it listens only on a loopback address or a Unix socket and refuses any other address at start; reaching it from elsewhere is an SSH tunnel or a proxy that the operator provides. A `Host` header that is not its own is a 421, against DNS rebinding. It serves `GET` only, fixes its tenant at start, and escapes every character that comes from a host: markup comes only from the source, links go only to its own routes, and the Content-Security-Policy allows nothing but one stylesheet by hash (`default-src 'none'`, no script, no frame, no form). Its connections, time and sizes are bounded. The tests inject markup into every field and send hostile Hub replies. The policy was not loaded in a real browser in this work (**Verify**).
- **SDKs** ([`sysora-sdk`](../crates/sdk/README.md), [`@sysora/sdk`](../packages/sdk/README.md), [ADR 0070](adr/0070-a-read-only-sdk-of-the-hub-read-api.md) and [ADR 0072](adr/0072-the-npm-sdk-checks-the-pinned-hub-after-the-handshake.md)). Read-only clients of the read API with no call that writes, a hard ceiling on every bound, no redirect followed, and no credential in any text they produce. The Rust client verifies the Hub by its pin before it presents its own certificate. The Node client cannot, and checks the pin after the handshake and before any request byte, so a server that is not the pinned Hub can learn the host id and tenant that the client certificate names, and nothing else.
- **Notifications and OpenTelemetry export** (Hub features `notify` and `otel`, off by default). They are the only places where the Hub sends data to an address that someone typed into a file, so they are constrained: the destination must match the `allow` list of its channel (default deny), must be `https://` unless it is on the same machine, and may not hold a user name, a query or a fragment; a redirect is never followed, no proxy is read from the environment, and a reply is bounded. Tokens and routing keys are references to a file or an environment variable, and so are the webhook URLs of Slack and Teams, which are refused as literals. A generic webhook URL that holds a secret should be given as `url_ref` too. A value read from a reference never appears in an error, a status or a log, and if a destination echoes it back it is scrubbed, including the path of the URL and its segments. Message text is redacted and chat markup is escaped, so a finding summary cannot add a link or a mention. Queues, retries, rates and reply sizes are bounded and no delivery blocks the ingest of records. The `allow` check compares the host in the URL and does **not** resolve it, so an allowed name that resolves to an internal address is reachable from the Hub (the usual server-side request forgery through DNS): list only names you control. Delivery is at least once, and a restart can repeat a notification.
- **Executor authority.** A Hub that authorizes actions on a host is **not built**. The protocol has no message for it and nothing in the Hub or the uplink can change a host. [ADR 0065](adr/0065-operators-read-the-hub-over-a-second-listener.md) says why and what it would need.
- **Known limits.** The CA key is a file: whoever reads it can mint identities for every tenant. The store and the spool are not encrypted by Sysora. The Hub store bundles SQLite 3.55.0 through rusqlite 0.44, which fixes RUSTSEC-2026-0459 (a database opened together with a write-ahead-log file written by a less trusted party), and `deny.toml` carries no advisory exceptions. The spool does not `fsync`, so a power loss can lose its newest records. The TLS `ring` provider is selected through one deprecated rustls constructor behind a single `#[allow(deprecated)]`. The HTTP client of the optional outbound features trusts the public web roots and has no pinning, and enabling either feature adds `aws-lc-sys`, which is built from C, to the Hub. Delivery to the real services (Slack, Teams, PagerDuty, a collector) was not tried, **Verify** before relying on it. Email notifications are not supported.

## Privacy

Implemented in the `sysora-redact` crate and the `[privacy]` and `[sampling]` tables of the [configuration](configuration.md#privacy).

- **Secret redaction is on by default** (`privacy.redact_secrets = true`). Every record the agent publishes, and the incidents of the status file, pass through the engine before a sink or a reader sees them. It masks PEM private keys, cloud and vendor token formats, JWTs, Bearer and Basic credentials, passwords in URLs, the values of fields named like a secret, and long random looking strings. IP addresses and e-mail addresses are masked on request (`mask_ip_addresses`, `mask_emails`). The masks name the kind, such as `[REDACTED:jwt]`, and the engine is deterministic and idempotent.
- **No external upload by default** (`privacy.external_upload = false`). The default agent has no network sink, so the key has no effect on it. A build with the `uplink` feature asks the policy before it enables `hub.send_status` or `hub.send_cases`, and refuses to start when the Hub address is not allowed. Findings and incidents sent to the Hub are not gated by it. The egress policy that the key and `allowed_destinations` configure is a library type, `sysora_redact::EgressPolicy`, that the components which send data off the host call before they send: an exact host, a `*.suffix`, an address or a CIDR range may be listed, local destinations are always allowed, and everything else is denied unless `external_upload` is true. The policy decides and the caller obeys, so a component that does not ask is not stopped by it.
- **Bounded.** An input over 1 MiB is truncated with a marker, the output is at most 8 times the input plus 64 bytes, a private key block is masked for at most 16 KiB, and the matcher is linear: 40 pathological inputs of 1 MiB each, among them the quadratic case that was found and fixed, finish in at most 0.4 seconds each in a debug build.
- **Measured on a synthetic corpus, not on real logs.** Recall is 100 percent for 18 of 22 generated secret kinds and at least 99.6 percent for the others, and 0 of 40,000 generated ordinary and identifier heavy log lines were changed. A bare hexadecimal string of 32 or 64 characters and a password with no key name around it are not detected, and base64 data URIs, multipart boundaries and long base62 request ids are masked by mistake. The [crate README](../crates/redact/README.md#measured-quality) has the table and how to reproduce it. Redaction lowers the chance that a secret leaves the host. It does not prove that none does.
- **Log fingerprints** group lines that differ in numbers, addresses, timestamps and identifiers into a template with a stable hash, after redaction, with a bounded number of templates and a counted overflow. `sysora redact --fingerprint` prints them.
- **Adaptive sampling** gives each source a budget of events per window and counts the drops. It is off by default and the status file shows the state.
- No request bodies or sensitive payloads are captured by default.
- The Reasoner is not part of the host agent. It runs where an operator runs `sysora reason`, with the providers file of that machine. An endpoint outside the user's own network is an explicit opt-in, because the provider must be declared `class = "external"`, and incident evidence is redacted before the egress gate sees it, see [Credentials and model providers](#credentials-and-model-providers). An external LLM API is used only when explicitly configured. A Reasoner that a Hub hosts is Conceptual.

## Credentials and model providers

This part is implemented in builds with the `intelligence` feature. The default build and the host agent contain none of it.

- A credential is a reference (`env:`, `file:` or `credential:`), never a value in a file. A literal key in `providers.toml` or on a command line is refused, and the message names the key and never repeats the value.
- A secret is a value that does not print: its `Debug` and `Display` are empty and its memory is zeroed on drop. A test lists the crates that may read the bytes, and fails when another crate does.
- A command that resolves a secret first sets the core size to zero and makes the process not dumpable. A key that a provider echoes back in an error is removed from it in its plain, JSON-escaped, percent-encoded, base64 and hexadecimal forms before the error is shown.
- A credential is not sent over `http://` to a host that is not a loopback address. The HTTP client does not follow redirects, so a key cannot be carried to another host, and it does not read a proxy from the environment.
- A GGUF model runs in a supervised child with an empty environment, its own key file, no core dump and bounded resources. See [ADR 0033](adr/0033-gguf-through-a-supervised-llama-server.md).
- Not built: scanning prompts for secrets by pattern or entropy, pseudonymization of identifiers, a private certificate authority, a proxy, the system keyring and the AWS credential chain. **Verify:** none of this was tried against a real cloud account.

## Distribution security

- No heavy model download and no privileged service installation during `npm install`. The small models are files inside the packages, not the result of an install script.
- Bundled weights come with a manifest of hashes. The agent verifies them when it loads a model and does not load one that fails the check.
- Models that are not bundled (the Reasoner, optional larger or third-party models) are pulled **explicitly**, from a **pinned revision**, with hash/signature verification.
- Systemd installation requires user authorization and uses a **dedicated user**.
- Prefer signed artifacts and CI with OIDC / trusted publishing.
- The npm `bin` entry is a minimal JS wrapper that forwards arguments via `spawn` **without a shell**.
- Support offline installation with a cache, and a clear uninstall.

Implemented in v0.1: the manifest of hashes and its check, and an agent that needs no network. The unit uses `DynamicUser=yes`, a transient unprivileged user, in place of a dedicated user account.

Implemented on this branch and described in [ADR 0043](adr/0043-distribution-trust.md): an Ed25519 signature over the manifest of a model pack (`manifest.toml.sig`), checked against keys that the operator pins in `[trust]`, and `sysora models pull`, which needs a pinned revision, checks the size of every file against the memory budget before it fetches one, refuses redirects to other hosts unless they are allowed, reads archives with a strict reader and installs atomically. The project key `ed25519:e7b29ec01bb40d7c575cd4f86d90eb08748e44b41063a4e84b558d02add5ebc7` (id `9d99c37a9d7e5069`) is built into the binary and signs `models/sysora-trained`, so that pack verifies without any setting. Its private half is held by a maintainer outside the repository, see [Signing the model pack](releasing.md#signing-the-model-pack), and the releases made before `manifest.toml.sig` was added carry the pack unsigned. The HTTP client is not in the release binaries: it is the `registry-http` build option, and pulling from Hugging Face or any real registry has not been run. **Verify.** The release workflow gained jobs that sign the tarballs with Sigstore, attest build provenance, sign the image and attach an SBOM, and the npm job checks that OIDC publishing is possible. They were checked with `actionlint` only and **no tag has run them**, so no release is signed yet, see [Verifying a release](distribution.md#verifying-a-release).

## Confinement

The agent does not confine itself. `deploy/` ships a systemd unit with hardening settings, a seccomp allowlist for container runtimes and an AppArmor profile that the operator applies from outside, see [Confinement profiles](deployment.md#confinement-profiles) and [ADR 0045](adr/0045-confinement-profiles.md). The seccomp list was derived from one traced run and the profiles were not loaded into a runtime or a kernel, so they are **unverified** there. No SELinux policy exists, and nothing in the process drops capabilities or installs a filter: those are not built.

## Illustrative default configuration

Conceptual. This is an illustration of the intended safe defaults, not a finalized schema. The earlier sketch used YAML. The agent reads TOML, so it is shown in TOML:

```toml conceptual
[agent]
mode = "observe"
interval = "10s"
telemetry_budget_mb = 32

[privacy]
external_upload = false
redact_secrets = true

[remediation]
enabled = false
require_approval = true

[models]
memory_budget_mb = 100

[reasoner]
enabled = false
```

[ADR 0018](adr/0018-operator-authority-in-a-policy-file.md) proposes that the `[remediation]` switch does not live in this file at all, but in a separate policy file that only root can write.

`reasoner` is the one model you connect yourself. In what is built it is not a table of this file but the role `reasoner` of `providers.toml`, which is unbound by default (see [distribution.md](distribution.md#connecting-the-reasoner)). The Predictor ships with the install and needs no key. A Hub address would be a key that is unset by default, because TOML has no null.

What the agent accepts today is a subset, and every other key above is refused with an `unknown field` error. `agent.mode`, `agent.telemetry_budget_mb`, `[remediation]` and `[reasoner]` do not exist, and `[privacy]` exists with the keys of [its reference](configuration.md#privacy). The sketch's `sample_interval` is `agent.interval`, and its `host_budget_mb` is `models.memory_budget_mb`. This is the part that is real:

```toml
[agent]
interval = "10s"

[models]
enabled = true
dir = "/usr/share/sysora/models"
memory_budget_mb = 100
```

The full reference is [Configuration](configuration.md).

## Threat model topics to develop

- Prompt injection through logs, code comments and commit messages.
- Compromised or impersonated host identity; certificate revocation.
- Poisoning of training data and of federated updates (future).
- Policy bypass through crafted action parameters.
- Sandbox escape when building or testing untrusted code.
- Denial of service through incident storms or inference exhaustion.

These should be expanded into a dedicated threat model and covered by security tests before any L3/L4 capability ships.
