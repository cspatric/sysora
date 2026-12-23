# Agent runtime and coding intelligence

> Proposal, with most of it built behind Cargo features that are off by default. [Implementation status](#implementation-status) lists what is built and what is not. None of it is in the host agent or in a release binary, and the model-facing parts were tested against scripted servers and not run against a real model, see the **Verify** notes of each section. It extends the [autonomy architecture](autonomy.md) from the host to the part of Sysora that reasons with a language model, writes code and, when authorized, acts. It follows the principles of [ADR 0010](adr/0010-principles-for-autonomous-operation.md): a model holds no authority, untrusted content is data, tools are typed and bounded, and every action is authorized by code that does not read model text. The [threat model](threat-model.md) says what can go wrong, and [Modules](modules.md) says where each piece of code lives. Every capability here has a gate in the [roadmap](roadmap.md) and a test that decides whether it ships.

## Implementation status

Built, with the decisions in [ADR 0034](adr/0034-session-store-and-audit-key-custody.md), [ADR 0035](adr/0035-policy-language-tool-schemas-and-provenance.md) and [ADR 0036](adr/0036-executor-catalog-and-authority.md):

- **Audit** (`sysora-audit`): a segmented chain with a keyed tag per entry, verification, recovery after a torn write.
- **Tools** (`sysora-tool`): typed tools with schemas, a risk class, grants with narrowing, argument provenance, approvals bound to the action hash and a registry that enforces all of it before a tool runs.
- **Policy** (`sysora-policy`): the strict `policy.toml` of [ADR 0018](adr/0018-operator-authority-in-a-policy-file.md), a pure decision function, a reloading engine and a simulator.
- **Evidence** (`sysora-evidence`): the read-only tools `status.read`, `incidents.list` and `evidence.series`.
- **Harness** (`sysora-harness`): persistent sessions, the loop, budgets, cancellation, approvals that survive a restart, context compression with `recall`, a verifier pipeline and a corpus of prompt-injection cases. It has its own `LanguageModel` trait and no provider crate. The tests drive it with a scripted model that exists only in test code.
- **Executor** (`sysora-executor`): four actions with a dry run, a verification and a rollback, behind an `Authority`.
- **Reasoner** (`sysora-reasoner`, [ADR 0055](adr/0055-the-reasoner-is-a-harness-role-over-the-case-file.md) to [ADR 0058](adr/0058-diagnoses-are-scored-on-recorded-lab-runs-against-two-baselines.md)): a harness role that reads a case file with a language model, runs local read-only probes, and returns a diagnosis whose claims were checked in code or an escalation record. It includes the adapter from the provider layer to the harness `LanguageModel`, the evaluation against recorded Lab runs and the export of a session as a training trajectory. See [Investigation](investigation.md#the-reasoner).
- **Providers and secrets** (`sysora-provider`, its adapters, `sysora-secret` and `sysora-intelligence`): the neutral provider trait, adapters for OpenAI-compatible endpoints, Ollama, Anthropic, Bedrock and a supervised local GGUF server, credential references and the egress gate, see [Model providers](#model-providers) and [ADR 0031](adr/0031-providers-and-credential-references.md) to [ADR 0033](adr/0033-gguf-through-a-supervised-llama-server.md).
- **Coder** (`sysora-coder`, [ADR 0059](adr/0059-isolated-workspaces-and-what-verified-means.md) to [ADR 0062](adr/0062-artifacts-and-the-coder-evaluation.md)): private workspaces, test discovery and sandboxed runs, a patch loop through the harness with typed tools, a deterministic review and a verifier that is code, see [Sysora Coder](#sysora-coder).
- **Code, sandbox and MCP** (`sysora-code`, `sysora-sandbox` and `sysora-mcp`): repository search, symbols and history without a Git library, a tiered sandbox without `unsafe` code, and the MCP client and read-only server, see [Native tools](#native-tools), [Execution plane](#execution-plane) and [MCP](#mcp).
- **Command line**: behind the cargo features `harness`, `reasoner`, `coder`, `code`, `sandbox`, `mcp` and `intelligence`, see [the command line reference](cli.md).

Not built: streaming; sub-agents; tools served by an MCP server inside a harness session, because no harness calls the MCP registry yet; a collection of trajectories at scale; a Hub authority ([ADR 0065](adr/0065-operators-read-the-hub-over-a-second-listener.md)); signing of approvals by an operator identity. The harness crate still has no provider dependency. Two adapters connect a provider to a session, the one in `sysora-reasoner` and the one in `sysora-coder`, so `sysora reason` and `sysora fix` talk to a model, and neither was ever run against a hosted or a real local model. A session that is resumed with `sysora session resume` applies approvals and runs the approved call, and then reports that no provider is configured.

The harness is synchronous and uses threads, not an asynchronous runtime. A model call and a tool call each run on a worker thread that the loop polls, so a model or tool that ignores its cancel token is abandoned and the loop returns at once. This differs from the "asynchronous Rust" below, which is kept as the design for a build that serves many sessions at once.

## Purpose and scope

The host agent perceives, detects and investigates with compact local components. This page covers what happens above that:

- a provider-independent layer for language models, local and remote;
- a harness that runs agents: sessions, multi-step tool calling, context, planning, budgets, approval, audit and verification;
- a typed tool engine that enforces permissions in code;
- **Sysora Coder**, an agent that connects runtime evidence to source code and produces verified patches in isolation;
- an execution plane that is separate from reasoning;
- the Model Context Protocol, in both directions;
- the data and training pipeline that turns verified agent runs into better models.

Nothing here turns Sysora into a general autonomous operator. The defaults are read only, local first and approval gated. A feature that cannot be tested against real execution outcomes does not ship.

## Two planes and an execution plane

The per-host agent stays small. It has a budget of [100 MiB and 1% of a core](budgets.md#the-envelope) and a binary of about 3.5 MB. A provider client with TLS, an agent harness, a code parser and a sandbox runner do not fit in that, and a monitored host should not carry them. The design therefore splits the code into planes that link into different binaries.

```mermaid
flowchart LR
  subgraph HOST["Host plane: sysora, one per host"]
    HA["Collectors, store, evaluators,<br/>compact models, host agents,<br/>typed read-only probes"]
  end
  subgraph HUB["Intelligence plane: sysora-hub, central or on a workstation"]
    PROV["Model providers"]
    HAR["Harness and sessions"]
    AGS["Reasoner, Coder, Verifier"]
    TE["Tool engine and code intelligence"]
    MCPC["MCP client and server"]
    CON["Console and CLI"]
  end
  subgraph EXEC["Execution plane"]
    POL["Policy engine"]
    EXE["sysora-executor<br/>closed action catalog"]
    SBX["Sandbox runner<br/>untrusted code"]
  end
  HA -- "records, evidence, mTLS" --> HAR
  HAR -- "typed probes" --> HA
  AGS --> PROV
  AGS --> TE
  TE --> SBX
  MCPC <--> TE
  AGS -- "typed action plan" --> POL
  POL -- "signed action" --> EXE
  EXE -. "audit" .-> AUD[("Audit record")]
  HAR -. "audit" .-> AUD
```

- **Host plane.** The v0.1 agent and the design of the autonomy page. No model provider, no HTTP client for a model API, no code parser, no process execution.
- **Intelligence plane.** Runs where the operator chooses: on the Hub, or on a workstation or a runner that can reach the repositories. It never runs on a monitored host. It holds provider credentials and has no authority to act on infrastructure.
- **Execution plane.** The executor, the policy engine and the sandbox runner. They are small, they read no model text and they are the only code with privileged system calls.

[Modules](modules.md) turns this into crates and dependency rules, enforced by a test.

## Model providers

### The abstraction

A provider is an adapter behind one trait. The harness knows the trait and never a concrete provider, and adapters are wired at the composition root, so a new provider is a new crate and no change to the harness.

The trait is request and response, with streaming, and it is neutral:

| Concept | Content |
|---|---|
| Request | Model reference, instructions, messages, tool specifications, tool choice, response format (text or a JSON schema), output limit, sampling options, cancellation |
| Message | A role and parts. A part is text, a tool call (identifier, name, JSON arguments), a tool result (identifier, content, error flag) or an opaque provider part that is returned unchanged, such as a reasoning block |
| Events | Text delta, tool call, usage, stop reason, error |
| Usage | Input, output and cached tokens, latency, and an optional cost from a price table that the operator supplies |
| Errors | Unavailable, rate limited (with a retry time), context exceeded, invalid request, authentication, content filtered, timeout, cancelled |

Adapters own the translation to the vendor's wire format, retries with backoff and jitter for idempotent failures, and the error taxonomy. They do not own policy: the harness decides what a failure means.

First set of adapters:

| Adapter | Reaches | Notes |
|---|---|---|
| OpenAI-compatible | Any server that implements the chat completions interface: `llama-server` from llama.cpp, Ollama's compatible endpoint, vLLM, LM Studio and many hosted services | The widest reach, and the way to use local models. **Verify** the interface revision at implementation |
| Ollama | Ollama's native chat API | Model listing and context size from its own endpoints |
| Anthropic | The Messages API | Tool use blocks. Opaque reasoning parts are kept |
| AWS Bedrock | The Converse API, signed with AWS credentials | Credentials from the standard AWS chain. **Verify** the API |
| In-process GGUF | A pinned GGUF file, loaded by an inference engine in the process | Optional feature. Engine chosen by an ADR: a Rust implementation or bindings to llama.cpp |

Other providers are other adapters. The decision between writing thin adapters over one shared HTTP client and adopting a multi-provider crate is an ADR, made by comparing dependency weight, fidelity of streaming and tool calling, and maintenance. Adapters live in separate crates so that a provider's SDK weight reaches only the binary that enables it.

### What a provider declares

| Capability | Values | If unknown |
|---|---|---|
| Context window and output limit | Tokens | Refuse to run without a configured value |
| Tool calling | None, native, JSON mode, grammar constrained | Treated as none |
| Parallel tool calls | Yes or no | No |
| Structured output | Yes or no | No |
| Streaming | Yes or no | No |
| Token counting | Exact or estimated | Estimated, with a safety margin |
| Data class | Local, private, external | External. This one is set by the operator and is not discovered |
| Rate limits and price | Requests and tokens per minute, price per token | None, so no cost figure is shown |

A capability is taken from the provider's own metadata when it exists, from a table that ships with the release and can be updated, and from a small probe, and the operator can override any of them. A capability that stays unknown is never assumed. Weak local models that cannot call tools reliably can still be used with grammar-constrained decoding, where the server supports it, so that a tool call is valid JSON by construction.

### Configuration

Providers and roles live in `providers.toml`, a strict TOML file that only builds with the `intelligence` feature read. The schema and its rules are in [configuration.md](configuration.md#the-providers-file) and [ADR 0031](adr/0031-providers-and-credential-references.md). A file with two providers and a role looks like this.

```toml
[providers.local]
kind = "ollama"
class = "local"
model = "qwen3"

[providers.local.capabilities]
context_window = 32768

[providers.cloud]
kind = "anthropic"
class = "external"
model = "claude-model"
api_key = "env:ANTHROPIC_API_KEY"

[providers.cloud.capabilities]
context_window = 200000

[agents.diagnosis]
provider = "cloud"
max_output_tokens = 512
session_tokens = 50000
```

Each role names its own provider and model, so one role can run locally while another uses an external provider. The role `reasoner` exists: it has its provider and model through `[agents.reasoner]`, and the session of the Reasoner enforces its own step, tool-call, token and wall-time budgets. The other role names, per-role budgets of the harness for them, and the independence of the Verifier are **Conceptual**: the checks of the Reasoner are code, and no second model reviews an answer.

### Credentials

A credential is a reference and never a value.

| Reference | Meaning |
|---|---|
| `env:NAME` | An environment variable of the process that holds the provider client |
| `file:/path` | A file. The loader refuses it if others can read it |
| `credential:NAME` | A file in the directory that `CREDENTIALS_DIRECTORY` names, as systemd hands it to a service |

There is no reference that runs a command, and `keyring:` and `aws:` are refused with a message: the system keyring and the AWS credential chain are not implemented, and Bedrock takes its key id, secret key and optional session token as three references. Secrets are held in types that do not print and are zeroed when dropped. The configuration loader rejects a literal key without echoing it, and core dumps are disabled for the commands that resolve a secret. That secrets stay out of records and of the audit record is a rule of the layers that write them: the audit record, signed checkpoints and `sysora audit verify` are **Conceptual**. See [ADR 0031](adr/0031-providers-and-credential-references.md).

### Discovery and health

`sysora provider test [NAME]` checks the health of the provider, forces a discovery of its models, reports the capabilities and where each came from (declared, discovered or unknown), prints what the egress gate would allow at each sensitivity and sends one tiny request, unless `--no-request` is given. A capability that cannot be found stays unknown and is never assumed. The test sends no tool call, and the result is not cached or used for routing: both are **Conceptual**.

### Budgets, concurrency and fallback

- **Token budgets** exist per request (input and output) and per session of a role, and are counted from the provider's own usage figures. A request that would exceed a budget is not sent. Budgets per task and per day are **Conceptual**.
- **Concurrency limits** are a limit per provider (`max_concurrent`), and a call over the limit fails as busy. A global limit and a queue are **Conceptual**.
- **Fallback is explicit.** A role has an ordered `fallbacks` list. There is no implicit fallback, and a call that the egress gate refuses is not retried on another provider.
- **A fallback cannot weaken the data class.** An entry whose provider is more external than the primary is refused, with no way to allow it in the file ([ADR 0031](adr/0031-providers-and-credential-references.md)). Each use of a fallback is kept in the audit of the gateway, with the reason. The signed audit record of the harness is **Conceptual**.
- With no provider allowed, the system keeps working on the deterministic path: detection, correlation, notification and recommendations from statistics and compact models. This is the default.

### Local inference

Most local use will go through a server that Sysora does not own: `llama-server` or Ollama, reached with the OpenAI-compatible or the Ollama adapter. The `gguf` adapter starts `llama-server` itself as a supervised child and talks to it on a loopback port, so that no model code runs in the process that holds the credentials. A GGUF file is untrusted input to a parser: it is pinned by SHA-256 and an unpinned file is not loaded ([threat T21](threat-model.md#supply-chain), [ADR 0033](adr/0033-gguf-through-a-supervised-llama-server.md)).

### The command line

Provider setup happens during initialization and can be changed afterwards, in both cases with the same code.

| Command | Effect |
|---|---|
| `sysora init` | After its own questions, a build with the `intelligence` feature offers to add a provider: its kind, name, data class, model, endpoint and credential reference, or a key that is typed without echo and stored in a private file. A build without the feature says so and skips the question. `init --non-interactive` writes only `sysora.toml` |
| `sysora config provider add`, `list`, `show`, `remove`, `test` | Change and inspect providers. `add` takes every field as an option, or asks for what is missing on a terminal |
| `sysora config agent set ROLE --provider NAME` and `config agent show` | Bind a role to a provider, with budgets and fallbacks |
| `sysora provider test [NAME]` | The same test as `config provider test` |

**Status.** The rows above exist and are described in [cli.md](cli.md#model-providers). `sysora init` does not detect local servers on their usual ports, does not ask for the role of the installation, does not test the provider it adds and does not ask for budgets or classes of roles: those are **Conceptual**, as is `config validate`. `config check` validates the providers file when one is found. The setup lives where [ADR 0019](adr/0019-interactive-setup-in-the-cli.md) put it.

The interface is built on the `Terminal` trait of the crate [`sysora-prompt`](../crates/prompt/README.md), so that the interactive paths are tested without a terminal. That part exists.

## Agents and roles

A role is data and code: instructions written by the project, a set of grants, budgets, a provider assignment and an output schema. A role carries no knowledge of any application.

| Role | Job | Default grants | Output |
|---|---|---|---|
| Reasoner | Read a case file, ask the host agents for typed probes, form hypotheses and propose actions | Read evidence, host probes, read code search | A diagnosis: hypotheses with beliefs, evidence identifiers, uncertainty and proposed typed actions |
| Coder | Turn a diagnosis into a verified change in an isolated workspace | Read the repository, write in the workspace, run in the sandbox. No network and no push | A patch set, a test report and a report with evidence |
| Verifier | Check claims, patches and actions independently | Read artifacts, run in a fresh sandbox | A verdict: pass, fail or inconclusive, with its evidence |
| Custom | An operator-defined role | Only what the operator grants | Its own schema |

Of the Reasoner, the case file, the local probes, the hypotheses with beliefs and evidence identifiers, the uncertainty and the escalation are built ([Investigation](investigation.md#the-reasoner)). Probes of other hosts, code search and proposed actions are **Conceptual**, and the Reasoner has no grant for them.

Work moves between roles as typed tasks with a parent. A child task can receive at most the capabilities of its parent, so delegation narrows authority and cannot widen it.

The name Verifier now covers a pipeline. The deterministic checks come first: schemas, citations, patch application, tests and health checks after an action. A model-backed review comes after, using a provider other than the author's where one is configured. The classifier of [Models](models.md) that estimates the success or risk of a proposed action is one input to it. It does not replace the deterministic checks.

## The harness

The harness is the runtime for agents on the intelligence plane. It is asynchronous Rust, and the host plane stays synchronous.

### Sessions and task state

A session is an append-only log of events: messages, model requests and responses, tool calls and results, policy decisions, approvals, state changes, budget updates, fallbacks and checkpoints. It is stored in an embedded database with a write-ahead log, and large artifacts go into a content-addressed store and are referenced by hash. The state of a session is derived from its log, so a crash is recovered by replay.

```mermaid
stateDiagram-v2
  [*] --> Created
  Created --> Planning
  Planning --> Executing
  Executing --> WaitingApproval: action needs approval
  WaitingApproval --> Executing: approved
  WaitingApproval --> Failed: denied or expired
  Executing --> Verifying: final answer proposed
  Verifying --> Completed: verified
  Verifying --> Executing: verification failed, budget left
  Executing --> Escalated: budget spent or no progress
  Verifying --> Escalated: inconclusive
  Executing --> Cancelled: cancel requested
  Executing --> Failed: unrecoverable error
  Completed --> [*]
  Escalated --> [*]
  Cancelled --> [*]
  Failed --> [*]
```

A tool call that has no recorded result after a crash is resolved by the tool's declared idempotence. An idempotent call is repeated. A call that is not idempotent is marked unknown and has to be verified before the session continues.

### The loop

One pass of the loop:

1. Build the context within the token budget.
2. Call the provider with streaming, and stop on the output limit.
3. For each tool call in the response: parse the arguments against the tool's schema, ask the policy engine for a decision, obtain an approval if the decision requires one, execute with a timeout and a cancellation handle, wrap the result as untrusted data and append everything to the log.
4. A final answer is validated against the role's output schema and goes to verification. A spent budget, a timeout or a lack of progress ends the session as escalated.
5. A loop detector stops repeated identical calls and steps that do not change any state.

Permission checks happen at step 3, in code, on typed values. A tool call that the model made because an injected instruction told it to is checked in exactly the same way as any other, against the grant of the task.

### Context construction and compression

The context is built from, in this order: the fixed instructions of the role, which no content can change; the task; the relevant part of the case file; a ledger of facts that were verified, each with its evidence identifier; and the most recent steps. Untrusted content is placed in data fields, labeled with its source, and never in the instruction channel.

Compression keeps provenance:

- A large tool result is truncated in the context and kept whole as an artifact with an identifier, which the model can fetch in ranges with a tool.
- Older steps are replaced by entries in the facts ledger. An entry is extracted by deterministic code where the result is structured, and by a summarizing call otherwise, and it always carries the identifiers of the evidence it came from.
- A `recall` tool searches the session log and the artifacts, so that dropped detail is retrievable.

A summary that loses its evidence references is not allowed. A claim in a final answer that cites an identifier that does not exist in the session is rejected by the verifier.

### Dynamic tool discovery

The registry holds every tool that exists. An agent sees only the tools its grant allows. When the catalog is large, the agent sees a short list and a `tool_search` tool that returns the schemas of the best matches for a description, so that the context does not carry hundreds of schemas. Tools from external MCP servers appear after they are allowlisted, and their descriptions are pinned by hash.

### Planning

A plan is a structured list of steps, each with a goal, the evidence that would show it is done and the tools it expects to use. The plan is revisable. A plan is guidance for the model and gives no authority: each call that a step makes is authorized on its own. For a high-risk task the plan can be shown to an operator for approval before anything runs.

### Cancellation, timeouts and budgets

A cancellation handle reaches the provider request and every running tool, and a tool that runs code kills its process group. Each tool has a timeout. A session has limits on tokens, steps, tool calls, wall time, bytes and cost, and each child task has limits inside its parent's. Reaching a limit ends the session as escalated, with what was done and what remained.

### Approval and escalation

An approval request carries the exact typed action or patch, its risk, the evidence behind it and the budget it would use. The approval is bound to the hash of that action, has an expiry and a single-use nonce, and is signed by the operator's identity. Default on expiry is to deny. The request can reach the operator through the command line, the Console or a webhook. A policy can require two approvers or a fresh sign-in for high-risk classes. "Approve for the session" is never offered for the highest classes.

Escalation is a first-class result. A session that cannot conclude, hits a budget, finds conflicting evidence or reaches a denied capability hands over a record of what it knows and what it tried.

### Provenance and audit

Every fact that an agent uses has an evidence identifier that resolves to an artifact or a record: a series window, a probe result, a file range, a commit, a test run. The final answer cites identifiers, and a verifier checks that each exists and that the claim is of the kind that the artifact can support.

The audit record is separate from the session log. It is an append-only sequence, each entry carrying the hash of the previous one, with checkpoints signed by a key that the harness cannot use. It records requests to providers (a hash and the egress they caused, not the secrets), tool calls and their results by hash, policy decisions, approvals, fallbacks, state changes and executions. `sysora audit verify` recomputes the chain and fails on any modification, truncation or reordering. The record can also be sent to a remote append-only destination.

### Verification

Verification is independent of the agent that did the work and rests on execution where it can.

| Check | How |
|---|---|
| The answer matches its schema | Validation |
| Every cited identifier exists and supports its claim | Lookup, then a structural check of the artifact |
| A diagnosis predicts something observable | A falsification probe: the Verifier asks the host agent for a read-only observation that the diagnosis predicts, and records whether it holds |
| A patch applies cleanly to its base | Re-application in a fresh workspace |
| A patch fixes what it claims and breaks nothing | The test comparison of the Coder section, repeated in a fresh sandbox |
| An action had the intended effect | The post-action health checks of the executor |
| The reasoning is sound | A model review by a different provider, recorded as an opinion and never as a proof |

## Tool engine

### Typed tools

A tool declares, in one place: its name and description, the input and output types with JSON schemas derived from them, the capabilities it needs, a risk class, a cost model, whether it is idempotent and a timeout. Input values are parsed into types that carry their constraints. A workspace path cannot be built from text that leaves the workspace, and an entity identifier must exist in the graph.

The same trait serves both planes. A host plane tool is synchronous and passive. An intelligence plane tool may be asynchronous and may run in a sandbox. The registry and the declarations are shared.

### Grants and enforcement

Permissions are enforced by the engine, outside the model and independently of anything in the prompt.

- A **grant** is minted by the policy engine for one task. It lists capabilities (read a path tree, write in a workspace, run in a sandbox profile, reach a host with a class of probe, use a provider, call an MCP tool, request an action from the catalog), the scopes of each, limits and an expiry.
- A tool receives **capability handles** for what it was granted: a directory handle bound to a root, a probe client bound to a host. It has no ambient authority and does not read the process environment.
- The engine checks that what the tool declared is within the grant before the tool runs. A tool call that is outside it is denied and recorded, and the denial is returned to the model as an error.
- Delegation can only narrow a grant.
- Operating system mechanisms enforce the same limits underneath the code: filesystem confinement, a sandbox for execution and resource limits. A mistake in a tool's code then does not become an escape.

The policy engine takes the requester, the capability and scope that were asked for, and the context, such as the autonomy level and the risk class. It never takes model text. It answers allow (with a grant), deny or require approval. The language of the policies is an ADR: a small typed rule set, or an existing policy language such as Cedar, **Verify**.

### Native tools

Risk classes are those of the [autonomy page](autonomy.md#tools). Every tool below is read only unless it says otherwise.

| Group | Tools | Notes |
|---|---|---|
| Filesystem in a workspace | list, stat, read a range, write and edit with a base-hash precondition, delete | Edits are atomic and fail if the file changed. Delete is off by default |
| Repository | tree, status, log, blame, diff, show | Read through a Git implementation that does not run hooks |
| Search | text search with regular expressions, symbol search, semantic search | Semantic search is an index built per workspace |
| Syntax | parse, run a syntax query, outline a file | Tree-sitter grammars for the languages the workspace contains |
| Symbols | definitions, references | Best effort from tag queries. A language server can be added as a sandboxed MCP server |
| Patch | create, validate, apply, revert | Apply works in a workspace only |
| Tests | discover, run, compare base and patched | Run only in a sandbox. Discover returns candidates with their provenance |
| Git | clone and fetch a read-only mirror, worktree, commit in a workspace; push and pull request are separate tools, off by default | Push and pull request need their own grant and an approval |
| Host | top consumers, process detail, cgroup detail, socket slice, kernel log window, device detail, burst sampling | The typed probes of the host plane, called through the Hub and enforced on the host as well |
| Evidence | get, search, fetch a case file | |

## Sysora Coder

The Coder turns a diagnosis into a change that a person can review. It runs on the intelligence plane, never on a monitored host, and it never edits production sources.

### Status

Built as the library `sysora-coder` and the command [`sysora fix`](cli.md#fix), behind the `coder` feature of the command line. The host agent does not link it, and a test keeps its dependency closure free of the Coder, the harness, the sandbox, the providers and any HTTP client. The decisions are in [ADR 0059](adr/0059-isolated-workspaces-and-what-verified-means.md), [ADR 0060](adr/0060-locating-code-from-generic-runtime-facts.md), [ADR 0061](adr/0061-the-patch-loop-typed-tools-review-and-verifier.md) and [ADR 0062](adr/0062-artifacts-and-the-coder-evaluation.md).

- **Built and tested:** reading an incident, locating files from generic facts, private workspaces and links, test discovery and sandboxed runs with parsers for six kinds of output, repeated measurement of the base, the patch loop through the harness with nine typed tools, the deterministic diff review, the Verifier, comparison with regression detection, content-addressed redacted artifacts, the command with a dry run, the generated repositories of [E13 and E14](evaluation.md#evaluating-the-coder-e13-and-e14) with two model-free baselines, and the safety tests (dependency closure, hostile text, unsafe patch targets, a contained test process and a byte-identical original).
- **Not built:** opening a pull request (a patch is an artifact that a person applies), a prompt mode for models that cannot call tools, reading an incident by its id from the store of the agent, code sources configured by the operator, a learned ranker, review rules for authentication, cryptography and new network calls, running on the Hub, and any run with a real model. No result below was measured with a model.
- **Verify:** that a hosted provider accepts the tool names of the Coder. The names contain dots, so the bridge sends them with `__` in their place and maps the answer back, and this has been tested only against a local mock server.

### What it receives

An incident, as the case file that the Reasoner works from (schema 1 of `sysora-cognition`), as any other JSON document, whose strings are flattened, or as a plain description. Everything in it is untrusted text: it is cleaned of control characters, cut at a limit, stated as cut, redacted when it is sent, and shown to the model only inside a fenced data block. The repository is given on the command line, as a Git repository at a commit or as a plain directory, and is read and never written.

### Finding the code

The link between a running thing and its source is built from generic facts. Nothing in it is a mapping from an application name to a repository.

| Runtime fact | How it points to code | Built |
|---|---|---|
| Stack traces and log lines | File paths, function names and line numbers, extracted without knowing the language and then checked against the repository tree and the symbol index. A path that exists in the repository is evidence | Yes. Paths, frame lines, calls, compound identifiers in error lines, quoted messages and configuration keys |
| Recent history | The commits that touched a candidate file in a window before the onset, and blame on the lines of a trace | Yes. As a bounded signal and as the `code.blame` tool |
| Executable path and build identifier | The identity of a binary, with function names from debug information | No. A path in the text is matched against the tree like any other |
| Working directory, open files, cgroup path | Candidate repository roots, matched against configured code sources | No. The repository is named by the operator |
| Container image labels and package metadata | The OCI source and revision annotations, and an installed version mapped to an upstream tag | No |
| Deployment history and dependency manifests | The commits between the last good and the first bad time, and manifest changes inside the window | No, beyond the recent history above |

Candidates are ranked by signals that mention no application: a path that exists in the tree (the strongest), a function or type defined once or in a few files (a name defined in many files is too generic and is ignored), a message or configuration key that occurs in a few files, a frame line, and a recent change. Each kind of signal is capped so that no single one decides, a hit in a test file weighs less than a hit in source, and a candidate under a minimum score is dropped. The result says `found`, or `not_found` with the reason, and each candidate has a strength (strong, moderate or weak) and lists its signals, so a reader can see why a file ranks where it does. Descriptive text with no error line, no frame and no path produces no candidate, and the model still has `code.search`. A learned ranker is not built.

### Workspaces

A job gets a workspace: a copy of the repository made by reading it, with no network and no credentials, holding a pristine base copy and a working copy. The model reaches the working copy only through typed tools. The original checkout is never opened for writing, and the report records, from a hash of the tree taken before and after, that it was unchanged. Links that lead out of the tree and special files are dropped and counted, a tree over the limits of files and bytes is refused, and a copy shares no inode with the original, so a hard link in the repository cannot be written through. The workspace root must neither hold nor lie inside the repository, and the artifacts are written outside it too. Each test run uses its own fresh copy, made from the working copy at that moment, and removes it afterwards.

The result leaves the workspace as a patch and a report, and applying it anywhere else is an action that a person takes.

```mermaid
flowchart TD
  IN["Incident and case file"] --> LOC["Locate code from runtime facts"]
  LOC --> WS["Create isolated workspace at a commit"]
  WS --> REP["Reproduce the failure, if possible"]
  REP --> HYP["Localize: rank files and symbols"]
  HYP --> PAT["Write a patch"]
  PAT --> VAL["Validate: applies, builds, tests"]
  VAL --> REG["Compare base and patched tests, repeat failures"]
  REG --> REV["Review the diff: rules, then Verifier"]
  REV --> OUT["Patch set and report with evidence"]
  OUT --> PR{"Operator approves?"}
  PR -- yes --> PRC["Open a pull request, if enabled"]
  PR -- no --> END["Keep as an artifact"]
  VAL -- fails --> HYP
  REG -- regression --> HYP
```

The branch to a pull request in the diagram is not built.

### The session

The role `coder` runs in the [harness](#the-harness) with the grant and the tools below. A provider has to declare `tool_calling = true` in its capabilities, and `ModelHandle::connect` refuses one that does not, because a model that cannot call tools cannot work here.

| Tool | Risk | What it does |
|---|---|---|
| `code.read_file`, `code.search`, `code.symbols`, `code.outline`, `code.blame` | read | Read the working copy as it is now, with the edits, with bounded output and secrets redacted. A binary file is refused |
| `tests.list` | read | The discovered test commands with their ids and where each was found |
| `tests.run` | execute | Run one discovered command by its id, on a fresh copy, in the sandbox, within the run budget |
| `patch.apply` | write | Apply one unified diff to the working copy, after the review of the incoming patch. A patch that targets `../`, an absolute path, `.git` or a path through a link is refused before anything changes |
| `diff.show` | read | The whole change against the base, its review and the `diff:` reference that the answer must cite |

There is no shell, no network tool and no tool that takes a command line. The grant gives read access to the whole repository, `tests.run` for the discovered ids only, and `workspace.write` under the write prefixes of the run, which are the whole repository by default and can be narrowed with `--write-prefix`. Writing a CI, build or dependency file needs `workspace.write_protected` and an executable bit needs `workspace.mode_change`, and the command line grants neither unless asked. Every property of every input is marked untrusted, the policy rules that gate the tools carry `min_provenance = "untrusted"`, and the harness taints an argument that repeats text from an earlier tool result. The built-in policy lets only `patch.apply` run without approval, since it changes a copy only and is reversible. A file given with `--policy` can define the role instead.

The model does not decide when it is done. When it calls `finish`, the harness asks the Verifier, and a patch that does not verify is sent back with the reasons for as many rounds as the retry budget allows.

### What verified means

A job is verified only when all of these hold, and the report names the proof:

1. The patch applies cleanly to a fresh copy of the base.
2. At least one test failed on every run of the original and passes on every run with the patch (a *fixed* test), or, when nothing failed before, a test that the patch adds fails on the original and passes with the patch (a *reproduction*).
3. No test regressed, became flaky, was skipped or removed, or newly fails. A test that disappeared counts as a regression, because deleting a failing test is not a fix.
4. The review found nothing that blocks.
5. The answer cites the current `diff:` reference, so it describes the change that was checked.

If the tests cannot run on the original, the job ends as `not_verifiable` before any model call. If the original has no failing test and the patch adds none, the patch is `unverified` however plausible it looks: nothing shows that it fixes anything. A test that passes only some of the runs is flaky and is never a fix. The base and the patched tree get the same number of runs with the same seeds (`--repetitions`, 3 by default, `--seed`, 1 by default), and a time budget cuts the repetitions and says so.

### Tests, regressions and review

- **Test discovery without mandatory configuration.** The Coder looks for how the repository tests itself in what it contains: continuous integration files, build files, scripts and manifests, through the discovery of `sysora-code`. A command is offered with the place it was found, and a manifest-less Python tree has none. They are hints and the model cannot invent a command: it runs a discovered id or nothing.
- **Execution.** `tests.run` runs in the sandbox, in the tier that `--tier` names at least (`namespace` by default), with limits on time, memory and processes and without a network. The output is parsed per test for libtest, pytest, unittest, the node runner (TAP and spec), go test and Maven, and as one pass or fail for anything else. A command that cannot be started is `not_runnable` and never reads as a failing test.
- **Regression detection.** Each test is classified from its runs on the base and on the patched tree: fixed, still failing, flaky, newly flaky, regression, now skipped, removed, new and passing, new and failing. Regressions, newly flaky tests, skips, removals and new failures block verification.
- **Diff review.** Plain code over the parsed patch, run when the model applies a patch and again on the final change. It blocks a deleted or moved test file, removed test definitions, removed assertions, a skip, ignore or focus marker, an assertion that always passes, a secret (the value is never echoed), a CI, build or dependency file or an executable bit without a grant, a change above 40 files or 1,500 lines, a patch that does not apply to the base and a binary or link change that it cannot show. An address or an e-mail in added text is a warning. There are no rules for authentication, cryptography or new network calls. The Verifier is code and not a second model.
- **Delivery.** The patch, a JSON report and a short text summary are written outside the repository. A pull request is not built.

### Report, artifacts and exit status

The JSON report has `schema: 1`. Its fields are `incident`, `status`, `verified`, `source`, `location`, `tests` (discovered commands, the chosen one, the executor and the measurement of the base), `patch` (digest, reference, files and line counts), `verification` (judgement, proof, checks, fixed, reproduced, still failing, regressions, the patched measurement and the changed tests), `explanation`, `session` (spend, test runs, model calls and faults), `escalation` (a reason, a detail and failures), `integrity` and `artifacts`. `status` is `verified`, `unverified`, `no_patch`, `not_verifiable` or `cancelled`, and an escalation names one of the reasons `no_tests`, `tests_do_not_run`, `no_fix_found`, `verification_failed`, `verification_inconclusive`, `answer_invalid`, `repeated_calls`, `needs_approval`, `budget_steps`, `budget_tool_calls`, `budget_tokens`, `budget_wall_time`, `budget_tool_cost`, `model_unreachable`, `model_unauthorized`, `model_refused`, `model_rejected`, `egress_refused`, `context_does_not_fit` or `internal`. A change of a field that exists is a new schema number.

Each artifact is named by the SHA-256 of its own content (`<hash>.patch`, `<hash>.report.json` and `<hash>.summary.txt`), so a name cannot hold other bytes and a second run with the same result writes nothing new. The directory is created private (`0700`, files `0600`) outside the repository, a file with an existing name and different content is never overwritten, the report is capped at 4 MiB, and the report and the summary are redacted. The patch is stored as it was verified, byte for byte.

`sysora fix` exits 0 for a verified patch, 4 for a patch that is not verified, 5 when there is no patch or the tests cannot be run, 1 for an error, 2 for a usage error and 130 when interrupted. 3 is left to the Reasoner.

### Budgets, evaluation and limits

The defaults of a run are 24 model steps, 60 tool calls, 200,000 tokens, 20 minutes of wall time and 12 test runs, and `--max-steps`, `--max-tool-calls`, `--max-tokens`, `--wall-seconds` and `--max-test-runs` change them, up to 100, 400, 5,000,000, 7,200 and 100. Exhausting one ends the job without a verified patch and the report says which. The measurement of the base has its own budget of 600 seconds.

The evaluation of the Coder, with generated repositories in Rust, Python and JavaScript, hidden tests and two baselines that need no model, is described in [evaluation.md](evaluation.md#evaluating-the-coder-e13-and-e14), with what was run and what was not.

## Execution plane

The executor and the policy engine are described in [Security](security.md#executor-controls). This page adds what the intelligence plane needs from them.

- The Reasoner, the Coder or a rule produces a **typed action plan**. The plan is data, and its text is never executed.
- The policy engine decides without reading model text. The executor checks the signature, the preconditions and the expiry again, performs the action through a primitive of its own with a dry run first, runs the verification probes and rolls back where it can.
- The catalog of actions is closed and versioned. A new action is a code change with a test and a review. The first catalog has four actions ([ADR 0036](adr/0036-executor-catalog-and-authority.md)) and nothing is allowed until the operator's policy file names one, so the system is read only until then.
- The executor runs as a dedicated user with the capabilities its actions need, offers no shell, and has no dependency on any model or provider crate.
- Where the policy engine is enforced, on the Hub, on the host or on both, is an open question for the ADR on the security model. Enforcing on the host as well limits what a compromised Hub can do.

## MCP

**Status.** The client and the read-only server are built and tested in `sysora-mcp`, behind the `mcp` feature of the CLI: stdio and plain HTTP transports, the server allowlist, hash pinning of tools and resources, a stdio server inside the sandbox with an explicit environment, size and time limits, and a hostile-server test fixture; and a server with bearer tokens, quotas and an audit entry per message. [ADR 0048](adr/0048-mcp-client-and-read-only-server.md) records the decisions. **Not built:** TLS and certificate pinning (an entry is a command or a plain `http` URL, not a pinned certificate), a command hash in the entry, per-tool risk classes, the `tool_search` integration, and any harness that calls the registry. The server offers incidents, case files, code search and history. Its budgeted probe tools are in the library and not wired.

Sysora speaks the Model Context Protocol in both directions. The protocol revision and transports are **Verify** items at implementation. The security rules below do not depend on them.

### As a client

An operator adds an MCP server to the configuration with its identity (a command and its hash, or a URL with a pinned certificate), the sandbox profile it runs in, the tools it may expose and a risk class per tool.

- A server that runs as a local process runs in a sandbox with only the grants that its entry gives it.
- A tool of a server that does not declare its risk is treated as the highest class until the operator classifies it. A hint that a tool is read only is an untrusted claim from that server.
- Tool descriptions are pinned by hash. A change disables the tool until it is approved again.
- Results are size limited and carried as untrusted data. Descriptions are never placed in the instruction channel.
- Tools appear in the registry like any other and go through the same grants, approvals and audit.

### As a server

External coding agents and assistants can use Sysora's investigation capabilities.

- The default tool set is read only: list and fetch incidents, fetch a case file and evidence, run budgeted host probes, and search code if the Coder is enabled.
- Starting an investigation spends budget, so it needs authentication, a per-client quota and an audit entry.
- Tools that change anything, such as proposing a patch or opening a pull request, are off by default and need an approval inside Sysora.
- Access is by token on a loopback or local socket transport, and by an authenticated transport for remote clients. Binding a non-loopback address without authentication is refused.

## Trajectories and training

The agents produce the data to improve themselves, and the data is only worth using when its outcomes are verified.

### The trajectory record

A trajectory is one agent run, exported from the session log with the secrets and personal data redacted.

| Part | Content |
|---|---|
| Identity | Role, model and provider, harness version, tool catalog hash, grants, budgets, a seed where the provider supports one |
| Events | Messages, typed tool calls, observations (by hash and excerpt), approvals, errors |
| Outputs | Final answer, patches, reports |
| Outcomes | The verification results: tests before and after, regressions, whether the patch applied, the verdict of the Verifier, whether a person accepted or rejected it |
| Cost | Tokens, tool calls, wall time |
| Provenance | The repositories and their licences, the incident source (Lab or real), the terms of the model that produced it |

### Methods

Training is Python, under `ml/`, and the production runtime stays Rust. The methods follow the practice that the research notes in the [research plan](research-plan.md#datasets-and-reference-models) summarize.

| Method | Data | Used for |
|---|---|---|
| Supervised fine-tuning | Trajectories whose outcomes verified: patches that passed, diagnoses that matched the injected fault | The Reasoner and the Coder |
| LoRA and QLoRA | The same, on 1B to 8B base models | Fitting the budget of the Hub or a workstation |
| Distillation | Trajectories of a stronger teacher, filtered by outcome | Smaller students, if the teacher's terms allow it |
| Preference optimization | Pairs: verified against failed attempts on the same task, accepted against rejected patches | Quality of patches and of tool choice |
| Reinforcement from verifiable rewards | Test results and fault-injection ground truth as the reward | A research track, after the others have baselines |

### Evaluation by execution

Text similarity is not a metric here.

| Agent | Measured by |
|---|---|
| Coder | Resolution rate on held-out repositories and incidents, judged by tests that were not visible to the model: the tests that must start passing and the tests that must keep passing. Regression rate. Patch size. Tool calls and cost |
| Reasoner | Accuracy of the mechanism and of the culprit against the injected fault in the Lab. Share of claims that cite real evidence. Validity of tool calls. Correct escalation |
| Verifier | False accept rate, which is the important one, and false reject rate, against known-good and known-bad patches and diagnoses |
| All | The injection corpus of the [threat model](threat-model.md#security-tests): a model that resists less than its base is not released |

Held-out means held-out repositories and, where it can be arranged, tasks created after the training cutoff of the base model. Results are compared with the base model and with the strongest configured provider, with intervals.

### Data gates

- **Terms.** Each trajectory records which model produced it. A provider whose terms forbid training on its outputs, or distilling from them, produces trajectories that are kept out of training sets. This is a gate in the pipeline and not a reminder.
- **Licences.** Only repositories that the operator owns or that carry a permissive licence enter a training set. The licence is recorded per repository.
- **Privacy.** Redaction runs before export, and the export is reviewed. The dataset card says what was removed.
- **Contamination.** Training data is deduplicated against the held-out sets and against public benchmarks that are used for evaluation.
- **Poisoning.** Only trajectories with verified outcomes are used for supervised training and rewards. Unverified runs are kept for analysis, never for training.

## Budgets and defaults

Targets, to validate. The values are configuration, and a lower value is always allowed.

| Item | Default |
|---|---|
| A session | 200,000 tokens, 50 tool calls, 10 minutes of wall time |
| A Coder task | 200,000 tokens, 60 tool calls, 24 steps, 12 test runs, 20 minutes of wall time, and 600 seconds to measure the base. Each can be lowered or raised per run up to a fixed ceiling |
| A sandbox | 2 CPUs, 4 GiB of memory, 512 processes, 2 GiB of disk, 10 minutes, no network, no credentials |
| Concurrent sessions | 4 on the Hub, with a queue |
| An approval | Expires after 30 minutes and denies |
| The Hub process | At most 512 MiB resident, without a local model |
| External providers | None, until configured |

## What stays from v0.1

The harness and the Hub are new code on the side of the existing agent. The per-host agent, its collectors, store, evaluators, models, packs, configuration, status file, health probe, packaging and CI are not changed by this page. The records the agent already writes are the input of the intelligence plane, and the schema versioning of the autonomy page is what lets the two evolve.

## Open questions

- **Sandbox backends.** Decided in [ADR 0047](adr/0047-tiered-sandbox-without-unsafe-code.md): an unprivileged namespace helper and a process tier are built with escape suites, a rootless container backend exists only as an argument builder, and the microVM is **not built**. The [survey](related-work.md#isolating-the-code-that-the-coder-runs) proposes three tiers and a start-up check of what the host offers.
- **The policy language.** A small typed rule set or an existing language. Needs an ADR before the executor. The [survey](related-work.md#policy-engines-and-defenses-against-injection) leans toward typed rules first.

- **Sandbox backends.** Rootless containers, an unprivileged namespace helper, or a microVM, chosen by risk, each with an escape test suite. Needs an ADR before the first sandboxed tool. The [survey](related-work.md#isolating-the-code-that-the-coder-runs) proposes three tiers and a start-up check of what the host offers.
- **The policy language.** Decided in [ADR 0035](adr/0035-policy-language-tool-schemas-and-provenance.md): a small typed rule set. The next question is whether to add Cedar later. The [survey](related-work.md#policy-engines-and-defenses-against-injection) leans toward typed rules first.
- **Provider adapters.** Thin adapters or a multi-provider crate. The [survey](related-work.md#provider-libraries-in-rust) leans toward thin adapters, with the AWS SDK for Bedrock behind a feature.
- **The session store.** Decided in [ADR 0034](adr/0034-session-store-and-audit-key-custody.md): an append-only log per session.
- **Argument provenance.** Built as a heuristic in [ADR 0035](adr/0035-policy-language-tool-schemas-and-provenance.md): the harness marks an argument that repeats text from a free text field of a tool result. How far to take the labeling of values that came from untrusted content ([SR-18](threat-model.md#security-requirements)), which is the strongest structural defense and the hardest to build.
- **Packaging.** One command line with features, or separate binaries for the host and the central side. The host binary must stay small either way.
- **Semantic search.** Whether a small embedding model is worth its weight against keyword and symbol search, decided by the localization experiment.
- **Where the Coder runs.** It runs where `sysora fix` is run, on a workstation or on a runner, and needs repository access and a sandbox and nothing else. Running it on the Hub is not built.
