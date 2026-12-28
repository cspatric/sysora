# 0014. Reasoning is separate from execution, with an independent policy engine

- **Status:** Accepted
- **Date:** 2026-12-11
- **Deciders:** Project owner

## Context

[ADR 0010](0010-principles-for-autonomous-operation.md) says that remediation is out of scope until its own ADR, and that a model is never a trust boundary. The new direction asks for agents that turn model reasoning into real, authorized and verifiable actions: infrastructure changes and code changes. It also requires that reasoning be separate from privileged execution, that tools enforce permissions independently of model instructions, and that no unrestricted root shell exist.

The risk is concrete. Logs, process names, repository files and tool results are all attacker-influenced text that ends up in a model's context. A model that holds authority can be steered into using it. The common mitigations in other agent tools are lists of allowed command prefixes and instructions in the prompt. A prefix list does not control what a permitted command does, and an instruction is a request that text can override.

## Decision

We will make authority a property of code that does not read model text.

1. **Models produce typed proposals.** A Reasoner or a Coder returns data: a diagnosis, a patch, or an action plan that names an entry of a closed catalog with typed parameters. A proposal grants nothing.
2. **The policy engine decides.** It takes a typed request: the requester, the capability and scope that were asked for, the autonomy level, the risk class and the context. It returns deny, allow with a grant, or require approval. It parses no free text from a model and links no provider crate ([modules](../modules.md#layers-and-rules), R4).
3. **Grants carry authority.** A grant is minted for one task, lists capabilities with scopes and limits, expires, and can only be narrowed when work is delegated. Tools receive capability handles for what the grant allows and no ambient authority.
4. **The executor performs actions.** It is a separate program with a closed, versioned catalog. It verifies a signature, the preconditions and the expiry, runs a dry run, performs the action through a primitive of its own, runs the verification probes, and rolls back where it can. It offers no shell, runs as a dedicated user with only the capabilities its catalog needs, and has a dependency list with no model code ([modules](../modules.md#layers-and-rules), R3).
5. **The first catalog is empty.** The system is read only until an action is added on purpose, with a test, a review and a policy.
6. **Approvals are bound.** At level L3 an approval names the hash of the exact action, expires, carries a one-time nonce and is signed by the operator's identity. The default on expiry is deny. The highest risk classes never offer "approve for the session".
7. **Code changes never touch production sources.** The Coder works in an isolated workspace at a stated commit, with no network and no credentials, and the result is a patch and a report. Applying a patch outside the workspace, pushing, or opening a pull request are separate tools with their own grants and approvals. Sysora does not merge and does not deploy.
8. **Everything is audited.** Requests, decisions, approvals, grants and executions are written to a hash-chained record whose checkpoints are signed by a key that the harness cannot use.

## Alternatives considered

- **A model with a shell tool and an allowlist of command prefixes.** Rejected. A prefix does not limit what the command does, arguments carry the effect, and the check reads model-produced strings. This is the pattern that the research on other products shows as weak ([related work](../related-work.md#patterns-across-the-field)).
- **Authority stated in the system prompt.** Rejected. It is a request to the model, and the model is the thing being steered.
- **Run the executor inside the Hub process.** Rejected. It puts privileged code in the same failure domain as the model client and the network-facing server.
- **Let the Verifier model decide whether an action is safe.** Rejected as the control. A model review is recorded as an opinion. The control is the policy and the deterministic checks.
- **A full policy language from the start.** Deferred. The language, a small typed rule set or an existing one such as Cedar, is its own ADR, written before the executor.

## Consequences

- **Positive:** a successful prompt injection is limited to what the task's grant allows, and the grant is small. The path from a model's text to a system change goes through code that can be tested, fuzzed and reviewed on its own.
- **Negative:** capability is slower to add. Each action needs a catalog entry, a policy, a verification and a test. Operators who want a general-purpose shell agent will not get one.
- **Risks:** a wrong policy is a vulnerability, so policies are simulated against recorded requests before they apply. Approval fatigue is real, so approval requests are specific, rare and rate limited, and the [threat model](../threat-model.md) lists it (T32).
- **Follow-ups:** ADRs for the policy language, for the sandbox backends and their escape test suites, for the custody of the audit signing key, and for where the policy engine is enforced (Hub, host or both). Experiment E11 and the security tests of the [threat model](../threat-model.md#security-tests) gate every step above read only.

## Implementation (2026-12-18)

The separation is built: `sysora-tool` and `sysora-policy` decide without reading model text and do not depend on a provider crate, `sysora-harness` has its own `LanguageModel` trait, and `sysora-executor` has a closed dependency closure that a test checks. The follow-ups now have ADRs: [0035](0035-policy-language-tool-schemas-and-provenance.md) for the policy language, [0034](0034-session-store-and-audit-key-custody.md) for the audit key custody and [0036](0036-executor-catalog-and-authority.md) for the executor. Where the policy engine is enforced is still open for the Hub: the policy is enforced on the host. Not built from this ADR: the signature of the operator on an approval and a sandbox backend.
