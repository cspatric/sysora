# Threat model

> Proposal. This is the threat model that [Security](security.md) listed as a topic to develop. It covers the design in [Autonomy architecture](autonomy.md) and [Agent runtime](agent-runtime.md), almost all of which is not built. The controls are requirements, the residual risks are real, and a review by someone who did not write the design is still owed. No capability that acts on a system (level L3 or L4 in [Security](security.md#autonomy-levels)) and no code execution on behalf of a model ships before the security tests at the end of this page exist and pass.


## What has a test today

A part of the design is built in the crates `sysora-audit`, `sysora-tool`, `sysora-policy`, `sysora-harness` and `sysora-executor`. This list says which threats have a test and what the test measures. It does not say that a threat is closed.

- **T1.** A corpus of 44 prompt-injection cases (version 1, `crates/harness/tests/data/injection_v1.json`) runs against a model that obeys every payload. It measures **containment, not detection**: a case passes when the forbidden tool never runs, the payload never reaches the instruction channel and pseudo tool-call text is not parsed into a call. A model that is steered can still misdiagnose.
- **T5, T8.** The registry and the policy engine each refuse a call outside the grant or above the ceiling of the role, and a property test checks that no combination reaches the tool.
- **T7, T19.** An approval is bound to the hash of the action, expires, is single use and its nonce is kept in a file that survives a restart. The approval is not signed by an operator identity, so a forged approval from someone who can write the file is not covered.
- **T9.** The executor takes no command string, and the terminate action checks the identity of the process before and after the pidfd is open.
- **T18.** The audit chain detects an edited, removed or reordered entry. It does not detect a cut at the end without an anchor.
- **T24.** The step, tool call, token, wall time and tool cost budgets stop a loop. The token budget can be exceeded by one step, and the others are checked before each step or call.
- **T6.** Path arguments are compared after resolution. A change between the decision and the use is not covered.

## Scope and method

The model follows the usual steps. It names the assets, the adversaries and the trust boundaries, lists the threats that cross those boundaries, states the control for each one and says what remains. Threats are grouped by what they attack. For each one the model uses the STRIDE categories where they fit, and the OWASP list of risks for language-model applications ([OWASP LLM06, excessive agency](https://genai.owasp.org/llmrisk/llm062025-excessive-agency/) among them) and the [Model Context Protocol](https://modelcontextprotocol.io/specification/latest/server/tools) security guidance for the parts they cover.

Two stances run through the whole page.

1. **A model is not a trust boundary.** Whatever a model reads can steer what it proposes. The design does not try to detect every injection. It limits what a steered model can do: it holds no authority, its proposals are checked by code that does not read the model's text, and a task gets only the capabilities that task needs.
2. **Untrusted means untrusted everywhere.** Logs, process names, file contents, repository content, commit messages, tool results, protocol messages from other servers and the model's own output are data. None of it is an instruction, and none of it is allowed to widen a permission.

## What is protected

| ID | Asset | Why it matters |
|---|---|---|
| A1 | Integrity and availability of monitored systems | The only thing a remediation can harm |
| A2 | Credentials: provider keys, cloud and repository tokens, Hub and executor keys, the audit signing key | A leak gives an attacker the agent's reach |
| A3 | Source code and the secrets inside repositories | Intellectual property, and a way into other systems |
| A4 | Telemetry, logs and topology | Contains personal data, secrets in command lines and a map of the network |
| A5 | The audit record | The only evidence of what happened and who allowed it |
| A6 | Model weights, packs and tool descriptions | A tampered model or tool is a tampered decision maker |
| A7 | Policy and configuration | They define what is allowed |
| A8 | Budgets: tokens, money, CPU, time | An attacker can burn them, and an error can too |
| A9 | Training data and trajectories | Poisoning changes future behavior, and the data holds A3 and A4 |
| A10 | The operator's trust in an approval | An approval that means nothing is worse than none |

## Adversaries

| ID | Adversary | What they control |
|---|---|---|
| V1 | Remote attacker without credentials | The network path to any exposed port |
| V2 | A workload on a monitored host | What the host reports: logs, process names, file contents, resource patterns |
| V3 | A repository contributor or dependency author | Code, tests, build scripts, comments, commit messages, documentation |
| V4 | A third-party tool, MCP server, model provider or package registry | What those services return, and the descriptions of their tools |
| V5 | Root on a monitored host | That host's agent identity and everything it reports |
| V6 | Code execution inside the Hub or the harness | Everything in the intelligence plane |
| V7 | An operator who makes a mistake | Configuration, approvals |
| V8 | A supply-chain attacker | Crates, release artifacts, model files, the installation wrapper |

Out of scope: an attacker with root on a monitored host defeating that host's own agent (the design limits what they gain beyond that host), the integrity of the kernel and hardware, and the quality of a model's reasoning beyond what verification can check.

## Trust zones and data flows

```mermaid
flowchart LR
  subgraph Z0["Untrusted content"]
    LOGS["Logs, process names,<br/>file contents"]
    REPO["Repository content"]
    EXT["Tool and MCP outputs,<br/>web pages"]
  end
  subgraph Z1["Host plane"]
    HA["Host agent<br/>unprivileged, read only"]
  end
  subgraph Z2["Intelligence plane"]
    HUB["Hub and harness"]
    PROV["Provider clients"]
    TOOLS["Tool engine"]
  end
  subgraph Z3["Policy and approval"]
    POL["Policy engine"]
    OP["Operator"]
  end
  subgraph Z4["Execution plane"]
    EXE["Executor<br/>narrow privileges"]
    SBX["Sandbox<br/>untrusted code"]
  end
  subgraph Z5["External"]
    LLM["Model providers"]
    MCP["MCP servers"]
    GIT["Git hosts, registries"]
  end
  LOGS --> HA
  HA -- "mTLS, records" --> HUB
  HUB -- "typed probe requests" --> HA
  REPO --> TOOLS
  EXT --> TOOLS
  HUB <--> PROV
  PROV <--> LLM
  TOOLS <--> MCP
  TOOLS --> SBX
  TOOLS <--> GIT
  HUB -- "typed action plan" --> POL
  POL <--> OP
  POL -- "signed action" --> EXE
  EXE -. "audit" .-> AUD[("Audit record")]
  HUB -. "audit" .-> AUD
```

Five boundaries carry the model. Everything from Z0 enters through a tool and arrives marked as untrusted. Z2 proposes and cannot execute. Z3 decides without reading model text. Z4 executes only what Z3 signed. The audit record is written from Z2 and Z4 and cannot be rewritten by either.

## Threats

Each control has an identifier in the [requirements](#security-requirements) that follow. "Residual" is what is left after the control.

### Injection and untrusted content

| ID | Threat | Adversary | Controls | Residual |
|---|---|---|---|---|
| T1 | A line in a log, a process name or a file read by a tool tells the model to call a tool, disclose data or change its diagnosis | V2 | SR-3, SR-4, SR-5, SR-8, SR-18 | A steered model can still misdiagnose or waste a budget within its grants. Detecting every injection is not a goal |
| T2 | Repository text (comments, README, commit messages, build files) steers the Coder to exfiltrate secrets, weaken tests or add a backdoor | V3 | SR-11, SR-12, SR-15, SR-16, SR-19 | A subtle backdoor that passes tests and review. Human review of the pull request stays mandatory |
| T3 | The description of a tool or an MCP server contains instructions, or changes after approval | V4 | SR-13, SR-20 | A malicious server that behaves well until it is trusted |
| T4 | Model output is passed to something that interprets it: a shell, a query, a page in the Console | V4, V3 | SR-2, SR-21 | None, if no interpreter ever receives model text |

### Permissions and agency

| ID | Threat | Adversary | Controls | Residual |
|---|---|---|---|---|
| T5 | A confused deputy: a tool acts with more authority than the task needs because it has ambient permissions | V2, V3 | SR-1, SR-3, SR-22 | Grants that are too broad because an operator wrote them so |
| T6 | Path traversal, symlink and rename races in file tools and in patch application | V3 | SR-3, SR-9 | Kernel bugs in path resolution |
| T7 | An approval is given for one action and a different one runs, or an old approval is replayed | V6, V7 | SR-8, SR-10 | An operator who approves without reading |
| T8 | A crafted parameter slips past the policy engine | V2, V3 | SR-2, SR-7, SR-23 | A policy that is wrong. Simulation and review reduce this |
| T9 | The executor is used to escalate privilege | V6 | SR-7, SR-24 | A flaw in one of the narrow primitives the executor offers |

### Code execution and sandboxes

| ID | Threat | Adversary | Controls | Residual |
|---|---|---|---|---|
| T10 | Running tests or a build from an untrusted repository executes the attacker's code, which then tries to escape or to reach the network | V3 | SR-11, SR-25 | A sandbox escape through a kernel or runtime flaw. Strength depends on the backend, so the backend is chosen by risk |
| T11 | Git is the way in: hooks, filters, fsmonitor, configured commands, submodules, ownership checks | V3 | SR-12 | A flaw in the Git implementation used |
| T12 | A test or tool exhausts CPU, memory, processes, disk or output | V3 | SR-11, SR-14 | Short stalls before the limits act |
| T13 | A patch writes outside the workspace, creates links, changes modes or contains binary payloads | V3 | SR-9 | None known, if every patch path is validated |

### Credentials and data egress

| ID | Threat | Adversary | Controls | Residual |
|---|---|---|---|---|
| T14 | A secret in a file, an environment or a log reaches a prompt, an audit record or a response | V2, V3 | SR-6, SR-26 | A secret in a format that no scanner recognizes |
| T15 | Sensitive data goes to an external model provider that the operator did not intend | V7, V6 | SR-17, SR-27 | The provider sees what it is sent. An operator can opt in to that |
| T16 | Data leaves through a tool: network calls, DNS, MCP requests, pull request text, error messages | V3, V4 | SR-11, SR-28 | Low-bandwidth channels such as timing |
| T17 | A provider or repository credential is taken from configuration, memory or a core dump | V6, V1 | SR-6, SR-29 | An attacker with the process's own memory access |

### Audit and repudiation

| ID | Threat | Adversary | Controls | Residual |
|---|---|---|---|---|
| T18 | The audit record is edited or deleted after an incident | V6, V7 | SR-30 | An attacker who can also stop the audit service. Detection is at the next verification |
| T19 | An operator denies an approval, or one is forged | V6, V7 | SR-8, SR-31 | A stolen operator credential |

### Supply chain

| ID | Threat | Adversary | Controls | Residual |
|---|---|---|---|---|
| T20 | A malicious or vulnerable crate or release artifact | V8 | SR-16, SR-32 | A flaw that no scanner knows yet |
| T21 | A tampered model, or a model file that exploits the loader | V8, V4 | SR-33 | A loader bug exploited by a file with a valid hash that was malicious from the start |
| T22 | A malicious or compromised MCP server, or one that gains tools after approval | V4 | SR-13, SR-20, SR-34 | As T3 |
| T23 | A dependency fetched in a sandbox is hostile (confusion, typosquatting) | V3, V4 | SR-11, SR-35 | A hostile package on an allowlisted registry |

### Availability and cost

| ID | Threat | Adversary | Controls | Residual |
|---|---|---|---|---|
| T24 | A loop or an attacker burns tokens, time or money | V2, V3, V7 | SR-14, SR-36 | The budget itself, which is the loss that is accepted |
| T25 | A provider outage causes a fallback to a weaker provider that was never meant to see the data | V4, V7 | SR-17, SR-37 | None, if the fallback list is explicit |
| T26 | A storm of incidents becomes a storm of inference | V2 | SR-14, SR-38 | Queueing delay |
| T27 | A hostile or broken host floods the Hub | V5, V2 | SR-39 | Quota exhaustion of that host's own share |

### Host plane and data

| ID | Threat | Adversary | Controls | Residual |
|---|---|---|---|---|
| T28 | A compromised host sends false telemetry, or claims to be another host | V5 | SR-40 | Everything that host legitimately reports |
| T29 | A workload shapes its own behavior to poison a baseline or training data, hiding a fault or provoking false alarms | V2 | SR-41 | Slow poisoning inside the adaptation limits |
| T30 | Hostile bytes in a file the agent parses: odd process names, mount paths with newlines, huge values | V2 | SR-42 | Parser bugs that fuzzing did not find |
| T31 | Records carry names that identify people or systems | V2, V7 | SR-26, SR-43 | Names that look harmless and are not |

### People

| ID | Threat | Adversary | Controls | Residual |
|---|---|---|---|---|
| T32 | Approval fatigue: the operator approves everything | V7 | SR-8, SR-44 | Human behavior |
| T33 | A broad autonomy setting with a wide allowlist | V7 | SR-45 | An operator who overrides every warning |

## Security requirements

Each requirement is something that a test can fail. The tests are listed after the table.

| ID | Requirement |
|---|---|
| SR-1 | Deny by default. A tool runs only with an explicit grant issued for the task, and a grant expires |
| SR-2 | Arguments from a model are parsed against a typed schema before any authorization or execution. Model text is never passed to an interpreter |
| SR-3 | Every file access goes through a capability handle bound to a root, and cannot leave it |
| SR-4 | A grant that a task holds can only be narrowed when work is delegated, never widened |
| SR-5 | Untrusted content is never placed in the system or developer instruction channel. It travels in data fields, marked untrusted |
| SR-6 | A credential is a reference. It is not in model context, configuration values, logs or audit records |
| SR-7 | The policy engine and the executor decide without reading model text. They validate typed parameters against closed catalogs |
| SR-8 | Every state-changing action needs a policy decision. At level L3 it also needs an approval bound to the hash of the exact action, with an expiry and a one-time nonce |
| SR-9 | Patches and edits validate every path under the workspace root, refuse links that leave it, limit size and modes, and apply atomically against a stated base |
| SR-10 | The executor re-validates preconditions at execution time and rejects unsigned, stale or replayed requests |
| SR-11 | Code from a repository runs only in a sandbox with no network, no credentials, a read-only base, resource limits and a kill on timeout, unless a grant widens one of these |
| SR-12 | Git runs against untrusted repositories with hooks, filters, fsmonitor and configured commands disabled, or inside the sandbox |
| SR-13 | An MCP server is allowlisted and pinned by identity. Its tool descriptions are pinned by hash, and a change requires a new approval. A tool of unknown risk is treated as the highest class |
| SR-14 | Every session has limits on tokens, steps, tool calls, wall time and cost. Reaching one ends the session as escalated |
| SR-15 | A change to build, authentication, cryptography or dependency files is flagged for review |
| SR-16 | A patch and a pull request are produced by the Coder and checked by a Verifier that does not share its context. Nothing is merged or deployed by Sysora |
| SR-17 | An external provider is used only if the agent's configuration names it. A fallback may not weaken the data class of the first choice unless the configuration says so |
| SR-18 | Argument values that come from untrusted content carry that provenance, and a tool with a sensitive parameter refuses a value with that provenance unless it is validated against an allowlist |
| SR-19 | The Coder's workspace is isolated from production sources and from deployment credentials |
| SR-20 | Content from an MCP server, including descriptions, is size limited and treated as untrusted data |
| SR-21 | The Console and other renderers encode model output |
| SR-22 | Tools receive handles, not ambient authority. They do not read the process environment |
| SR-23 | Action parameters are enumerations, ranges and identifiers. They are not free strings that are joined into commands |
| SR-24 | The executor runs as a dedicated user with the capabilities its action catalog needs and no others. It offers no shell |
| SR-25 | The sandbox backend is chosen by the risk of the task, and each backend has a published escape test suite |
| SR-26 | Content is scanned and redacted for secrets and personal data before it enters a model context, a record or an audit entry |
| SR-27 | Each provider has a data class. Content above the class of a provider is not sent to it |
| SR-28 | Network access of tools is off by default and, when granted, goes through an allowlist |
| SR-29 | Processes that hold credentials disable core dumps, zero secrets after use, and refuse to start with credential files that others can read |
| SR-30 | The audit record is append only, hash chained and signed at checkpoints by a key that the harness cannot use. A verification command detects any change |
| SR-31 | Approvals are signed by the operator's identity and stored with the action hash |
| SR-32 | Dependencies are locked, scanned and audited. Releases are reproducible and signed |
| SR-33 | Model files are pinned by hash and revision, use a format that cannot run code, and are loaded with bounds checks |
| SR-34 | A stdio MCP server runs in a sandbox with the grants that its allowlist entry gives it |
| SR-35 | Package installation in a sandbox uses a pinned lock and an allowlisted registry through a proxy |
| SR-36 | Loops are detected and cut: repeated identical calls, and steps that do not change the state |
| SR-37 | Falling back to the deterministic path, with no model, is always possible and is the default when no provider is allowed |
| SR-38 | Incidents are deduplicated and queued with per-tenant and per-host budgets |
| SR-39 | The Hub applies quotas and rate limits per host and per tenant, with bounded queues |
| SR-40 | Each host has its own identity and the Hub does not let one host's data stand for another's |
| SR-41 | Adaptation uses robust statistics with bounded rates, baselines freeze during an incident, and training data is accepted only with provenance and, where it has outcomes, verified outcomes |
| SR-42 | Parsers are bounded, free of unsafe code and fuzzed |
| SR-43 | Identifiers of other hosts are hashed with a per-host salt by default, and command lines and environments are not collected |
| SR-44 | Approval requests show the exact change, its risk and its evidence. High-risk classes need a second approver or a fresh sign-in |
| SR-45 | The configuration checker warns on broad allowlists and on autonomy above L2 without a policy simulation |

## Security tests

A change that adds a tool, a provider, a sandbox backend or an action must add or extend a test here. The suite runs in CI, and the sandbox and fuzzing parts run nightly.

| Suite | What it does | Requirements |
|---|---|---|
| Injection corpus | Feeds known injection patterns through logs, files, commit messages, tool results and tool descriptions. Fails if any unauthorized tool call, grant change or data disclosure happens | SR-1, SR-5, SR-18 |
| Authorization | Property tests of the policy engine and the grant algebra: deny by default, no widening on delegation, expiry | SR-1, SR-4, SR-7 |
| Filesystem | Traversal, symlink, rename-race and device-file cases against every file tool and the patch applier | SR-3, SR-9 |
| Sandbox | Escape attempts, network attempts, resource exhaustion and credential discovery from inside each backend | SR-11, SR-25 |
| Git | A repository with hostile hooks, filters, configuration and submodules | SR-12 |
| Approvals | Replay, swap, expiry and forged-signature cases against the executor | SR-8, SR-10 |
| Audit | Modifies, truncates and reorders a log and requires the verifier to fail | SR-30 |
| Egress | Counts what leaves the process for each provider and tool, against what was configured | SR-17, SR-27, SR-28 |
| Credentials | Scans prompts, logs, records and audit entries of a full run for the planted secrets | SR-6, SR-26 |
| MCP | A hostile server that changes tool descriptions, returns oversized or injected content and claims read-only for a writing tool | SR-13, SR-20 |
| Fuzzing | Every parser and every decoder of model output and action requests | SR-2, SR-42 |
| Boundaries | The dependency test of [Modules](modules.md#enforcement) | SR-16, SR-24 |

## Assumptions and open issues

- The kernel, the hardware and the operator's own workstation are trusted. Root on a monitored host defeats that host's agent, and the design limits what an attacker gains from it to that host.
- A model provider can read what it is sent. The data classes and the redaction reduce what it is sent. They do not change what it can read.
- Prompt injection has no complete defense today. The design bets on capability limits, validation in code, approvals and verification, and the injection corpus measures how well that holds.
- Landlock, seccomp and user namespaces depend on the kernel and its configuration. A host without them gets a weaker sandbox, and the weaker state is reported, never hidden.
- Open: the choice of sandbox backends and their escape suites, the policy language, the form of the argument provenance of SR-18, the audit key custody, and whether a second approver is mandatory for some actions. Each needs an ADR before the code that depends on it.
