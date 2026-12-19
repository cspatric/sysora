# sysora-policy

The operator's authority for agents that call tools, written in a file that the agent cannot write, and a decision function that has no side effects.

The crate implements [ADR 0018](../../docs/adr/0018-operator-authority-in-a-policy-file.md) and the policy language of [ADR 0035](../../docs/adr/0035-policy-language-tool-schemas-and-provenance.md). It reads no model text. It decides about typed calls that [`sysora-tool`](../tool/README.md) already validated, and it depends on no provider crate.

## What it does

- **Loads `policy.toml` and refuses a file that is not safe to trust.** The reader refuses a file, or a directory above it, that root does not own or that a group or another user can write. It refuses a symbolic link in the path. It opens the file without following links and checks the owner and the mode on the open descriptor, so the file cannot be swapped between the check and the read. A user-level installation can accept the current user as an owner with `Trust::current_user_allowed()`, which gives up the separation from the agent and says so in the CLI.
- **Parses strictly.** The file is TOML. A key that the format does not know is an error, and so is every value that is out of range. A policy that is absent, empty or invalid is replaced by a policy that denies everything.
- **Decides with a pure function.** `decide(policy, request, rates)` takes a policy, a request and a snapshot of rate counters, and returns `Allow`, `NeedsApproval` or `Deny` with the rule that decided. It reads no clock, no file and no counter. It never panics, whatever the request holds.
- **Keeps the last valid policy.** `PolicyStore::reload` keeps the policy in force when a new file is invalid or has the wrong permissions, and says so. A file that was deleted removes the authority.
- **Counts rates in one place.** `Engine::authorize` takes the snapshot, decides and records the use under one lock, so two threads cannot both take the last slot of a rate limit.
- **Says what it would do.** `describe` prints a policy in plain words, and `simulate` replays a file of calls against a policy without acting.

## The file

```toml
version = 1

[roles.diagnoser]
ceiling = "read"
autonomy = "observe"
max_sensitivity = "identifying"

[roles.steward]
ceiling = "write-host"
autonomy = "autonomous-within-policy"

[[deny]]
id = "no-system-secrets"
tool = "*"
arguments.path = { path_prefix = ["/etc/shadow", "/root"] }

[[allow]]
id = "read-series"
roles = ["diagnoser", "steward"]
tool = "evidence.series"
expires = 2027-06-30T00:00:00Z
arguments.series = { one_of = ["mem.used_percent", "cpu.usage_percent"] }
arguments.seconds = { min = 1, max = 3600 }
rate = { calls = 60, per = "1h" }

[[allow]]
id = "memory-high-at-night"
roles = ["steward"]
tool = "action.memory_high"
expires = 2027-06-30T00:00:00Z
approval = "never"
windows = [{ days = ["sat", "sun"], from = "02:00", to = "05:00" }]
arguments.bytes = { min = 1048576, max = 17179869184 }
```

| Part | Meaning |
| --- | --- |
| `version` | Always `1`. Any other value is refused. |
| `[roles.NAME]` | `ceiling` is the highest risk class a role may call (`read`, `simulate`, `write-workspace`, `write-host`, `privileged`). `autonomy` is one of `off`, `observe`, `propose`, `approve` and `autonomous-within-policy`. `max_sensitivity` is the highest data class that a tool may return to the role, `aggregate` when it is absent. There is no default role. |
| `[[deny]]` | A rule that stops a call. It beats every allow rule. `roles` is optional and means every role when absent. `tool` may be `*`. `expires` is optional. |
| `[[allow]]` | A rule that lets a call through. `roles`, `tool` and `expires` are required. `tool` is one tool name or a namespace such as `evidence.*`, and never every tool. |
| `arguments.NAME` | One typed matcher per argument: `one_of` (strings), `equals` (a string, number or boolean), `min` and `max` (a numeric range) or `path_prefix` (roots under which the canonical path must lie). There is no pattern matcher, and none of them reads a command line. |
| `unlisted_arguments` | `"deny"` by default: a call that carries an argument that the rule does not name does not match. `"allow"` opens that for the rule. A tool that gains an argument does not widen a rule that was written before. |
| `min_provenance` | The least trusted origin that an argument may have (`untrusted`, `model-generated`, `operator`, `trusted`), `model-generated` by default. An argument that a matcher validates is exempt, because the operator wrote every value that it accepts. |
| `max_sensitivity` | A data class that narrows the role for this rule. It cannot raise it. |
| `approval` | `inherit` (default), `always` or `never`. `never` is valid only with one exact tool, at least one window and roles that are all `autonomous-within-policy`. |
| `windows` | UTC windows with `days`, `from` and `to` (`HH:MM`, `to` may be `24:00`). The rule matches inside any of them. |
| `rate` | `calls` per `per` (`1s` to `7d`, at most 1000 calls). |
| `note` | Free text for the operator, shown by `describe`. |

## How a call is decided

1. No valid policy, an unknown role or a role at `off`: **deny**.
2. The grant must not be expired, must allow the risk class and must cover every capability that the tool needs. The registry checks this before the policy, and the policy checks it again so that a caller that skips the registry is still stopped.
3. The risk class must not be above the role ceiling and the role autonomy must reach it: `observe` reaches `read`, `propose` reaches `simulate`, `approve` and above reach every class up to the ceiling.
4. The data class that the tool returns must not be above the data class of the role.
5. The first **deny** rule that applies: **deny**. A deny rule applies unless an argument clearly differs from its matcher. An argument that cannot be compared, such as a path that cannot be resolved, counts as a possible match.
6. The first **allow** rule in file order whose conditions all hold decides. The conditions, in order, are the role, the tool, the expiry, the arguments, the provenance, the data class, the window and the rate. A rule that fails a condition lets the next rule try, so a rule with a window and a later rule without one give "automatic inside the window, approval outside".
7. No rule matched: **deny**, with the reason taken from the rule that came closest.
8. The rule that matched decides about approval. `always` needs approval. `inherit` needs it for a call that changes state. `never` skips it only for an autonomous role, a reversible tool and a risk class below `privileged`. A role at `approve` needs approval for every call that changes state whatever the rule says. A request that carries a human approval turns **needs approval** into **allow** and never turns a denial into anything else.

The decision names the rule and a reason that holds argument names and classes, never argument values.

## Paths

A matcher on a path compares the canonical path of the argument with the canonical roots. The engine canonicalizes the request paths before it decides, following links and removing `..`, so that `/var/lib/sysora/../../etc/shadow` is not inside `/var/lib/sysora`. A path that does not exist yet resolves through its parent directory. A path that cannot be resolved matches no allow rule and counts as a possible match for a deny rule. A root that does not exist on the host gives a warning and still protects, because a path under it cannot exist either.

## Bounds

| What | Limit |
| --- | --- |
| Policy file | 256 KiB |
| Roles and rules | 16 and 256 |
| Arguments, windows per rule | 16 and 8 |
| `one_of` values | 64 values of at most 256 bytes |
| Roots in `path_prefix`, list elements compared | 16 and 64 |
| Rate limit | 1000 calls, 1 second to 7 days |
| Rate counters | At most the calls of each rule, so at most 256 000 timestamps |
| Paths canonicalized per call | 64 |

## Example

```rust
use std::collections::BTreeMap;

use serde_json::json;
use sysora_policy::{Decision, FixedResolver, Policy, RateSnapshot, Request, decide, parse_utc};
use sysora_tool::{Grant, Provenance, RiskClass, Sensitivity};

let text = r#"
version = 1

[roles.diagnoser]
ceiling = "read"
autonomy = "observe"

[[allow]]
id = "read-series"
roles = ["diagnoser"]
tool = "evidence.series"
expires = 2027-06-30T00:00:00Z
arguments.series = { one_of = ["mem.used_percent"] }
"#;
let now = parse_utc("2026-12-18T10:30:00Z")?;
let policy = Policy::parse(text, now, &FixedResolver::new())?;

let request = Request {
    role: "diagnoser".to_owned(),
    tool: "evidence.series".to_owned(),
    risk: RiskClass::Read,
    reversible: false,
    output_sensitivity: Sensitivity::Aggregate,
    arguments: json!({ "series": "mem.used_percent" }),
    argument_provenance: BTreeMap::new(),
    default_provenance: Provenance::ModelGenerated,
    requirements: Vec::new(),
    grant: Grant::new("grant-1", "diagnoser", Vec::new(), RiskClass::Read)?,
    at: now,
    approved: false,
    canonical: BTreeMap::new(),
};
let decision = decide(&policy, &request, &RateSnapshot::new());
assert_eq!(decision, Decision::Allow { rule: "read-series".to_owned(), approved: false });
# Ok::<(), Box<dyn std::error::Error>>(())
```

## What it does not do

- **It decides and does not enforce.** The harness and the executor call `Engine::authorize` before they run anything, and nothing here stops a program that skips them.
- **The file is protected by the operating system, not by a signature.** Anyone who can write it as root can change the authority, and the policy hash in the audit trail is what shows that it changed.
- **A path is resolved once.** A link that changes between the decision and the use is not seen here. A tool that touches the file checks the capability again with `Handle::permits_path`.
- **Rate counters live in memory.** A restart forgets them unless the embedder stores `Engine::ledger_entries` and restores them. The executor does.
- **Time comes from the caller.** The windows and the expiries use the clock of the caller, which is not authenticated here.
- **A `ConfigMap` does not pass.** Kubernetes mounts a `ConfigMap` through symbolic links, which the reader refuses by design. A `subPath` mount is a regular file.
- **It cannot see what a tool does with an argument.** A matcher bounds the values that the operator accepted.
