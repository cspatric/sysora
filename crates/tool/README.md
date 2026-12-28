# sysora-tool

The contract between an agent and the things it can do. A tool is typed: it declares an input and an output schema, a risk class, a cost and the capabilities it needs, and the `Registry` refuses any call that does not match before the tool sees it. The crate depends on no model, provider or policy code. The policy engine (`sysora-policy`) and the harness (`sysora-harness`) build on it.

```rust
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use sysora_telemetry::Timestamp;
use sysora_tool::{
    Admission, Call, CancelToken, Capability, Cost, Descriptor, Execution, Grant, ObjectSchema,
    Origin, Registry, RiskClass, Schema, Sensitivity, SystemClock, Tool, ToolError, ToolOutput,
};

struct Uptime {
    descriptor: Descriptor,
}

impl Tool for Uptime {
    fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }

    fn requirements(&self, _: &Value) -> Result<Vec<Capability>, ToolError> {
        Ok(vec![Capability::any("status.read")])
    }

    fn execute(&self, _: &Execution<'_>) -> Result<ToolOutput, ToolError> {
        Ok(ToolOutput::new(json!({ "seconds": 42 })))
    }
}

let registry = Registry::new();
registry.register(
    Arc::new(Uptime {
        descriptor: Descriptor {
            name: "status.uptime".to_owned(),
            description: "Reports how long the agent has been running.".to_owned(),
            risk: RiskClass::Read,
            cost: Cost::new(1),
            input: Schema::object(ObjectSchema::new()),
            output: Schema::object(ObjectSchema::new().required(
                "seconds",
                Schema::integer(Some(0), None),
                "seconds since start",
            )),
            output_sensitivity: Sensitivity::Aggregate,
            idempotent: true,
            reversible: false,
            capability_kinds: vec!["status.read".to_owned()],
            max_output_bytes: 256,
            timeout: Duration::from_secs(2),
            origin: Origin::Builtin,
        },
    }),
    Admission::Builtin,
)?;

let grant = Grant::new("g1", "diagnoser", vec![Capability::any("status.read")], RiskClass::Read)?;
let call = Call::new("c1", "status.uptime", json!({}), "diagnoser", grant);
let prepared = registry.prepare(&call, Timestamp::from_unix_millis(1_000))?;
let output = registry.execute(&prepared, &CancelToken::new(), &SystemClock)?;
assert_eq!(output.value["seconds"], 42);
# Ok::<(), Box<dyn std::error::Error>>(())
```

## What a call has to be

`Registry::prepare` runs these checks in order and stops at the first that fails, naming it in a `Refusal`. Nothing has run by then.

1. The tool exists, and the grant has not expired.
2. The risk class of the tool is not above the ceiling of the grant.
3. The definition of the tool is the one that was registered (see external tools).
4. The arguments are at most 16 KiB and conform to the input schema.
5. Every argument has at least the provenance its property asks for.
6. The tool, given the arguments, names the exact capabilities it needs, and the grant covers each of them.

`Registry::execute` repeats the grant checks, gives the tool a `Handle` that holds only those capabilities, runs it with panics caught, and then checks the output against the output schema, the output size limit and the shape of the evidence references. The registry cannot interrupt a tool that ignores its `CancelToken` or its timeout: the caller that needs a hard stop runs the tool on its own thread, as `sysora-harness` does.

## Schemas

`Schema` is hand written, not derived. It describes closed objects (an unknown property is an error), strings with a byte limit and a format (`free`, `identifier`, `path`), integers and numbers with optional inclusive bounds, choices, lists with an item limit, and booleans. Integers must be JSON integers, `1.0` is not one. A path must be absolute and in normal form: no `.` or `..`, no empty component, no trailing slash. Validation errors carry a JSON pointer to the offending value and never echo free text.

`Schema::to_json_schema` writes the JSON Schema (draft 2020-12) that is shown to a model: `additionalProperties` is `false` and each property carries `x-sysora-provenance`. `Schema::check_definition` bounds the schemas themselves (depth 6, 32 properties per object, 64 choices, 512 list items, 8 KiB of text) and is run when a tool is registered.

## Risk, cost and data classes

| Type | Values, from least to most |
| --- | --- |
| `RiskClass` | `read`, `simulate`, `write-workspace`, `write-host`, `privileged` |
| `Sensitivity` (what a tool can return) | `aggregate`, `identifying`, `restricted`, `secret` |
| `Provenance` (where an argument came from) | `untrusted`, `model-generated`, `operator`, `trusted` |

`Cost` is an abstract number of units that the harness adds up against a budget.

## Grants and capabilities

A `Capability` is a kind (`series.read`) and a `Scope`: anything, a set of names, or a path prefix that covers whole components (`/var/lib` covers `/var/lib/x`, not `/var/library`). A `Grant` holds capabilities, a ceiling and an optional expiry. `Grant::delegate` can only narrow: every capability of the child must be covered by one of the parent, the ceiling cannot rise, the expiry cannot move later, and the depth is at most 4. A randomized test checks that no sequence of requests widens a grant.

A tool does not read ambient state to learn what it may do. It returns, from `requirements`, the capabilities this exact call needs, and receives a `Handle` with those and no others.

## Provenance of arguments

A `Call` marks each argument with where it came from, `model-generated` by default. An input property declares the weakest provenance it accepts, `model-generated` by default, so an argument copied from untrusted content is refused unless the tool says otherwise. For an output property the same field says whether the value may carry text from outside Sysora (`untrusted`): the harness uses it to mark later arguments that repeat such text.

## Approvals

An `Approval` names the digest of one exact action (`action_digest` over the kind, the name, the canonical form of the arguments and the digest of the tool definition), an approver, a window of at most 24 hours and a nonce. `Approval::check` refuses a different action, an expired or future-dated approval and a malformed nonce. `NonceLedger::consume` makes it single use, forgets expired entries and refuses new approvals when it is full instead of dropping a nonce. Nothing here proves who the approver is: the approver is a name the caller recorded.

## Discovery and external tools

`Registry::describe` lists what a grant can use, `search` filters that list, and `catalog_digest` identifies the exact set of tools and definitions so a session can record it. Tools can be added and removed while the registry is in use. A tool registered with `Admission::External` is classified `privileged` unless the operator classified it, and the registry snapshots its definition: if the definition the tool reports later differs from the registered one, calls are refused with `DescriptorChanged`. No external tool loader exists yet, this is the extension point for one.

## Bounds

| Item | Bound |
| --- | --- |
| Arguments of a call | 16 KiB |
| Output of a tool | The `max_output_bytes` of its descriptor, at most 256 KiB, and at most 64 evidence references of 128 bytes |
| Registered tools | 256 |
| Search results | 20 |
| Delegation depth | 4 |
| Used nonces remembered | 4096 by default, then new approvals are refused |
