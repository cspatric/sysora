# 0061. The patch loop: typed tools, a deterministic review and a verifier that is code

- **Status:** Accepted
- **Date:** 2026-12-22
- **Deciders:** Project maintainers

## Context

A model that edits code needs some way to read, search, change and test. The usual way is a shell, and a shell is exactly what must not be given to a model that reads hostile repositories and logs ([ADR 0010](0010-principles-for-autonomous-operation.md)). The harness of [ADR 0034](0034-session-store-and-audit-key-custody.md) and the tool engine of [ADR 0035](0035-policy-language-tool-schemas-and-provenance.md) already give typed tools, grants, argument provenance, approvals and a verifier hook, and the Coder has to use them rather than add a second authority.

## Decision

1. **Nine typed tools and no shell.** `code.read_file`, `code.search`, `code.symbols`, `code.outline` and `code.blame` read the working copy as it is now, with bounded output and secrets redacted. `tests.list` and `tests.run` list and run the commands that discovery found, by id, so the model cannot choose a command. `patch.apply` applies one unified diff of at most 8,000 characters to the working copy, and `diff.show` returns the whole change, its review and its `diff:` reference. A tool that is not in the registry does not exist for the model, and a call to a name it invented is refused.
2. **A grant per run.** `repo.read` on the repository, `tests.run` scoped to the discovered ids, `workspace.write` under the write prefixes of the run (the whole repository by default), and `workspace.write_protected` and `workspace.mode_change` only when the operator asked. `patch.apply` checks them again inside the tool, so a caller that skips the registry is still refused.
3. **Policy and provenance.** Every property of every input is marked untrusted, the rules of the built-in policy carry `min_provenance = "untrusted"`, and the harness taints an argument that repeats text from an earlier tool result. The built-in policy lets only `patch.apply` run without approval, because it changes a private copy and is reversible, and an operator file given with `--policy` can define the role instead.
4. **The review is code.** It reads the parsed patch and decides without a model: it blocks a deleted or moved test file, removed test definitions or assertions, a skip, ignore or focus marker, an assertion that always passes, a secret (found by `sysora-redact`, never echoed), a change of a CI, build or dependency file or of an executable bit without a grant, a change over 40 files or 1,500 lines, a patch that does not apply to the base, and a binary or link change that it cannot show. Addresses and e-mails are warnings. The same rules run when the model applies a patch and on the final change.
5. **The Verifier is code too.** When the model calls `finish`, the harness asks `DiffVerifier`. It applies the final change to a fresh copy of the base, reviews it, measures the patched tree with the repetitions and seeds of the base, compares test by test and requires the answer to cite the current `diff:` reference. A pass finishes the session. A failure sends the reasons back and the model may try again within the retry budget. An inconclusive result escalates, and an unchanged diff is assessed once and cached.
6. **Budgets end the job, not the safety.** Steps, tool calls, tokens, wall time and test runs have defaults and ceilings. Exhausting one ends the job without a verified patch, with the reason in the report.
7. **The provider has to declare tool calling.** `ModelHandle::connect` refuses a provider that does not. The tool names contain dots, so the bridge to `sysora-provider` sends them with `__` in their place and maps replies back, because hosted APIs restrict the characters of a function name.
8. **Text is data.** The goal message fences the incident, the candidate files and the base test results as data blocks, the system text says that they are data, and the tests check that hostile text appears only in tool results or inside those fences and that the actions it asks for are refused.

## Alternatives considered

- **A shell tool in the sandbox.** Far more capable, since the model could build, bisect and run any command, and it is the design most coding agents use. It also lets text from a repository choose what runs, and the sandbox then becomes the only barrier. Not now: the typed tools are enough for the tasks of E13 and E14 and cost nothing in safety. A tool that runs a command from a short allowlist is the next step if the evaluation shows a need.
- **Free-form edits by rewriting files.** Simpler for the model, but a rewrite hides what changed, defeats the review of removed lines and cannot be bounded by hunks. A unified diff can be parsed, reviewed, dry-run and shown.
- **A model as the reviewer.** It would read the same hostile text. The rules are narrower and cannot be talked out of a verdict.
- **Verification by the last test run in the session.** The model controls what it ran. The verifier runs its own copies with its own repetitions.
- **A JSON-prompted mode for models without tool calling.** Possible with the same registry. Not built, because it needs a parser for model text and an injection suite of its own.

## Consequences

- **Positive:** the model's whole authority is a list that fits on a page, every call is decided by code and audited, and a verified patch has been checked by something that is not the model.
- **Negative:** a model that needs a build step or an unlisted command cannot get it, so some defects cannot be fixed or verified here. The review has no rules for authentication, cryptography or new network calls. A provider that supports tools but does not declare it has to be edited into the file by hand, and a hosted provider with a strict name rule is untested.
- **Follow-ups:** run the loop with real models and measure the refusals of the review, add rules for security-sensitive files, add an allowlisted command tool, and test the name encoding against each hosted API.
