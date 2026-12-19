# Security and remediation

> Proposal. The controls below are requirements for the design. None of the remediation, policy, executor, Hub transport or privacy controls is implemented yet. [What v0.1 does today](#what-v01-does-today) says what the agent does, and [SECURITY.md](../SECURITY.md) is the policy for reporting a vulnerability.
>
> Direction update. The [threat model](threat-model.md) and [ADR 0014](adr/0014-reasoning-separate-from-execution.md) refine this page for the intelligence and execution planes, and [ADR 0015](adr/0015-model-providers-data-classes-and-egress.md) covers data sent to model providers. They are proposals that wait for approval, and this page is updated line by line when they are accepted.

## What v0.1 does today

The v0.1 agent is read only, and there is nothing in it to authorize.

- It has the behavior of L0 Observe and, with the forecast detector, L1 Predict. It cannot recommend or execute anything, so it has no autonomy setting.
- It opens no port, makes no network call and needs no capability. The systemd unit and the container image run it as an unprivileged user. It writes its status file, its records and its logs, and nothing else.
- One optional setting adds a permission. `collectors.cgroup.names`, off by default, makes the agent send a read request to a container runtime's Unix socket. Access to the Docker socket is equivalent to root on the host, so turn it on only where you accept that, and prefer a read-only filtering proxy. The names that come back are untrusted input: only `[A-Za-z0-9][A-Za-z0-9_.-]{0,127}` is accepted, the answer is capped at 4 MiB and the lookup is bounded in time. See [Container names](deployment.md#container-names).
- The systemd unit and the Kubernetes DaemonSet harden it further. [Deployment](deployment.md) lists the settings, and [Security trade-offs of host mounts](deployment.md#security-trade-offs-of-host-mounts) states the exposure that observing a node from a pod needs.
- A model pack is checked before use. The agent verifies the SHA-256 digest of every weight file before it reads a weight, applies a memory budget, and rejects a model that fails either check while it keeps running. See [The model pack](observers.md#the-model-pack).
- The configuration refuses keys it does not know, so a mistyped security-relevant key fails at start instead of being ignored ([ADR 0009](adr/0009-toml-configuration.md)).
- It collects numbers from procfs, sysfs and cgroup v2. It reads no request body, log or process command line. With container names turned on, the answer of the runtime does hold the command and the labels of each container: the agent reads it into memory, keeps the identifier and the names, and does not log or record the rest. Series labels carry names taken from the host, such as mount points, device and interface names, cgroup paths, container names when you turn them on, and the host name, and records carry them. There is no redaction. If those names are sensitive on your hosts, treat the records as sensitive.

The rest of this page is the design for the parts that do not exist.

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

## Hub and transport security

### The Hub

Implemented, see [the Hub](hub.md) and the decisions [ADR 0040](adr/0040-hub-wire-protocol.md), [ADR 0041](adr/0041-hub-credentials-and-enrollment.md) and [ADR 0042](adr/0042-hub-store.md).

- **Transport.** TLS 1.3 only with mutual authentication, no plaintext mode and no downgrade. The agent pins the SHA-256 of the Hub's CA, so a public CA cannot impersonate the Hub. Session resumption is off. The agent dials out and has no listening socket, and no message lets the Hub command the agent.
- **Identity.** One certificate per host for a key that never leaves the host. Enrollment takes a single-use, expiring token and a proof of possession, and failed attempts are rate limited per address. The Hub keeps the CA key in a `0600` file under a `0700` directory and refuses to start when they are looser.
- **Revocation.** A revoked credential is refused at the handshake and a live session ends within a second. Renewal runs over the session, and the old credential retires after a grace period.
- **Tenant isolation.** The tenant is taken from the credential and never from a message, every store function takes it, and the primary keys contain it. Tests cover colliding names and a cross-tenant case file.
- **Bounded input.** Every frame, batch, record and case file has a limit checked before allocation, the HTTP parser of the API is bounded, and a malformed or oversized input ends the connection. The Hub bounds connections, per-host rate, hosts per tenant and bytes per tenant.
- **Data that leaves the host.** `redaction = "strict"` is the default: summaries are removed and unusual label values are replaced by a pseudonym derived from SHA-256. A pseudonym can be confirmed by anyone who can guess the value.
- **Read API.** A Unix socket, `0600`, with a peer uid check. Whoever can use it can read all tenants and enroll or revoke hosts. A TCP API with client authentication is not built and `api_listen = "tcp:…"` is refused.
- **Known limits.** The CA key is a file: whoever reads it can mint identities for every tenant. The store and the spool are not encrypted by Sysora. The bundled SQLite 3.53.2 is affected by RUSTSEC-2026-0459 (a database opened together with a write-ahead-log file written by a less trusted party); the Hub opens only its own file, `deny.toml` ignores the advisory with that reason, and the fix needs Rust 1.89 and rusqlite 0.44. The spool does not `fsync`, so a power loss can lose its newest records. The TLS `ring` provider is selected through one deprecated rustls constructor behind a single `#[allow(deprecated)]`.
- Webhooks, Slack, Teams and email notifications are not built. They would need authentication, retries and redaction.

## Privacy

Conceptual. The agent has no `[privacy]` table and rejects one. It uploads nothing because it makes no network call, and it redacts nothing because it collects no free text.

- **No external upload by default** (`privacy.external_upload = false`).
- Secret redaction on by default (`privacy.redact_secrets = true`).
- No request bodies or sensitive payloads are captured by default.
- The Reasoner is configured on the Hub. An endpoint outside the user's own network is an explicit opt-in, and incident evidence is redacted before it is sent. An external LLM API is used only when explicitly configured.

## Distribution security

- No heavy model download and no privileged service installation during `npm install`. The small models are files inside the packages, not the result of an install script.
- Bundled weights come with a manifest of hashes. The agent verifies them when it loads a model and does not load one that fails the check.
- Models that are not bundled (the Reasoner, optional larger or third-party models) are pulled **explicitly**, from a **pinned revision**, with hash/signature verification.
- Systemd installation requires user authorization and uses a **dedicated user**.
- Prefer signed artifacts and CI with OIDC / trusted publishing.
- The npm `bin` entry is a minimal JS wrapper that forwards arguments via `spawn` **without a shell**.
- Support offline installation with a cache, and a clear uninstall.

Implemented in v0.1: the manifest of hashes and its check, and an agent that needs no network. The unit uses `DynamicUser=yes`, a transient unprivileged user, in place of a dedicated user account. Conceptual: pinned pulls, signature verification, signed artifacts, trusted publishing and the npm wrapper. The release workflow publishes SHA-256 files and signs nothing.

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

`reasoner` is the one model you connect yourself, on the Hub, and it is disabled by default (see [distribution.md](distribution.md#connecting-the-reasoner)). The Predictor ships with the install and needs no key. A Hub address would be a key that is unset by default, because TOML has no null.

What the agent accepts today is a subset, and every other key above is refused with an `unknown field` error. `agent.mode`, `agent.telemetry_budget_mb`, `[privacy]`, `[remediation]` and `[reasoner]` do not exist. The sketch's `sample_interval` is `agent.interval`, and its `host_budget_mb` is `models.memory_budget_mb`. This is the part that is real:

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
