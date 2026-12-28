# 0035. The policy language, the typed tools and the provenance of arguments

- **Status:** Accepted
- **Date:** 2026-12-18
- **Deciders:** Project owner

## Context

[ADR 0018](0018-operator-authority-in-a-policy-file.md) fixes where the operator writes authority and how the file is protected. It leaves the body of the file, the shape of a tool and the place of enforcement open. A model proposes calls, tools return text from files and logs, and that text can say anything.

## Decision

1. **Tools are typed.** A tool has a name, a risk class, a cost, an input schema and an output schema, a sensitivity for its output, flags for idempotent and reversible, a time limit and an output limit. The schema is hand written, closed by default and bounded. Unknown arguments are refused.
2. **Risk classes** are `read < simulate < write-workspace < write-host < privileged`. They map to the levels of [autonomy](../autonomy.md): a role with autonomy `off` reaches nothing, `observe` reaches read, `propose` reaches simulate, `approve` reaches writes only through a person, and `autonomous-within-policy` reaches the reversible writes of rules that say `approval = "never"`.
3. **A grant is capability based.** It lists capabilities with scopes, has a ceiling and an expiry, and can only be narrowed when it is delegated. A call outside it never runs, independent of the policy.
4. **The policy has roles, deny rules and allow rules.** A role has a ceiling, an autonomy level and the highest data class it may read. A deny rule applies first. Allow rules are tried in file order and the first one that matches in every condition wins: role, tool, expiry, arguments, provenance, data class, window and rate. An allow without an expiry is refused. A rule that says `never` for approval needs one exact tool, a window and roles that are all autonomous. A call that no rule covers is denied, and the denial names the rule that came closest.
5. **Arguments are checked by matchers**: equals, one of, range and path prefix. Paths are compared after they are resolved, one missing level is resolved through its parent, and a dangling link is refused.
6. **Provenance has four levels**: untrusted, model generated, operator and trusted. Every argument has one, and a tool says what an argument needs. The harness marks an argument as untrusted when it contains text from a free text field of an earlier tool result. This is a heuristic: it matches strings, it does not follow meaning.
7. **Enforcement is in code that reads no model text.** The registry checks the grant, the schema and the provenance, and the policy engine decides afterwards. They are separate and each one refuses on its own, which tests check. The engine does not depend on a provider crate.
8. **The decision is pure.** `decide` takes the policy, a snapshot of the rate counters and the request. A reload that fails keeps the previous policy, a missing file denies everything.

## Alternatives considered

- **Cedar or Rego.** Deferred by ADR 0018, and still not needed: the rules here are small and the engine stays dependency free.
- **JSON Schema from a crate.** Not chosen. The subset that is needed is small and a hand written schema is closed by construction.

## Consequences

- **Positive:** an operator can simulate calls against a policy before it applies, and every denial gives a reason.
- **Negative:** the taint heuristic misses a value that the model rewrites. Rate counters live in memory unless the caller keeps them (the executor does). A path can change between the decision and the use. A ConfigMap that is a symbolic link is refused as a policy file.
- **Not built:** a Hub that enforces the policy, and a sandbox for external tools.
