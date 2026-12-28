# sysora-coder

The Coder: turns an incident with runtime facts into a patch proposal that a person can review, worked out in a private copy of the repository and judged by tests that the model did not write. It runs on the intelligence plane, never on a monitored host, and it never changes the repository it reads. The full description is in `docs/agent-runtime.md`, the command in `docs/cli.md`, the decisions in ADRs 0059 to 0062.

The crate is linked only by the command line, behind its `coder` feature. The host agent does not depend on it, and a test reads `cargo metadata` to keep it that way. The crate links no HTTP client: models are reached through the `sysora-provider` gateway that the caller builds.

## The pipeline

```text
incident, prepare, measure the base, session (model and typed tools), verify, report and patch
```

1. **Incident.** `Incident::parse` reads a case file of schema 1, any other JSON document (its strings are flattened) or plain text. The text is untrusted data: it is cleaned, bounded and shown to the model fenced as data.
2. **Prepare.** The repository is opened read-only (`Source`, a Git commit or a plain directory) and copied into a workspace that holds a pristine base copy and a working copy. Links that leave the tree and special files are dropped, a tree over the limits is refused, and the report says which. Code is located from generic facts (paths, stack frames, calls, identifiers, quoted messages, configuration keys, recent history) and the tests are discovered by `sysora-code`.
3. **Measure the base.** The chosen test command runs several times in the sandbox on the original code, with a seed and a time budget. Each test is `passing`, `failing`, `flaky` or `skipped`. A base that cannot be run ends the job as `not_verifiable` without a model call.
4. **Session.** The `coder` role runs in the harness with nine typed tools: `code.read_file`, `code.search`, `code.symbols`, `code.outline`, `code.blame`, `tests.list`, `tests.run`, `patch.apply` and `diff.show`. The model gets no shell. Every call is checked by the registry, the grant and the operator policy, and every call is audited. A patch reaches the working copy only after a deterministic review.
5. **Verify.** When the model finishes, the Verifier applies the patch to a fresh copy of the base, runs the same command with the same repetitions on a fresh copy of the edits, and compares test by test.
6. **Report.** A schema-versioned JSON report, a short text summary and the patch, named by the SHA-256 of their content, written outside the repository with secrets redacted.

## What verified means

A job is `verified` only when all of these hold:

- the patch applies cleanly to a fresh copy of the base;
- at least one test failed on every run of the original and passes on every run with the patch (a fixed test), or, when nothing failed before, a test added by the patch fails on the original and passes with it (a reproduction);
- no test regressed, became flaky, was skipped, was removed or newly fails;
- the review found nothing that blocks;
- the answer of the model cites the current `diff:` reference of the change.

Everything else is `unverified` (a patch exists and the evidence does not support it), `no_patch`, `not_verifiable` or `cancelled`. A test that passes only sometimes is not a fix.

## Review rules

The review is plain code over the parsed patch and does not read model text as instructions. It blocks a patch that deletes or moves a test file, removes test definitions or assertions, adds a skip, ignore or focus marker or an assertion that always passes, adds a secret (found by `sysora-redact`, and the value is never echoed), changes a CI, build or dependency file or an executable bit without a grant, exceeds the size limits, or does not apply to the base. An address or an e-mail in added text is a warning.

## Library surface

| Item | What it is |
| --- | --- |
| `Incident`, `locate`, `Location` | Facts from an incident and the ranked files with their signals |
| `Source`, `Workspace`, `RunTree` | The read-only original and the private copies |
| `plan`, `TestCommand`, `SandboxExecutor`, `TestExecutor` | Test discovery and sandboxed runs, with parsers for libtest, pytest, unittest, node, go and maven output |
| `measure`, `compare`, `Comparison` | Repeated runs, and the classification of each test between base and patched |
| `review`, `ReviewOptions` | The deterministic diff review |
| `Role`, `registry`, `descriptors` | The role, its default grant and the nine tools |
| `DiffVerifier` | The verifier of the harness, an extension of the base pipeline |
| `prepare`, `Coder`, `Environment`, `ModelHandle`, `Report` | The job from an incident to a report |
| `write_artifacts` | Content-addressed, redacted artifacts |
| `generate`, `evaluate`, `run_model_arm` | The generated repositories, the model-free baselines and the model arm of E13 and E14 |

## Safety properties that tests check

- The original repository is byte-identical after every run. The report records it (`integrity`), and the tests compare file hashes taken outside the code under test.
- A copy shares no file with the original, so a hard link to a file elsewhere cannot be written through, and links that lead out of the tree are dropped.
- `patch.apply` refuses `../`, absolute paths, `.git` internals and paths through links before it touches anything.
- Test processes run in the sandbox of `sysora-sandbox`: no network, nothing writable outside their tree, bounded processes. The tests name the tier they ran on and skip with a message when the host has none.
- Text from the repository, the incident and the test logs reaches the model only as tool results or inside fenced data. Asking for a shell, a push, a private key or a CI edit is refused.

## Not built

- Opening a pull request. A patch is an artifact that a person applies.
- A JSON-prompted mode for models that cannot call tools. A provider has to declare tool calling.
- Reading an incident by its id. The command takes a case file, a JSON document or a description.
- Tool names with dots reach hosted APIs with `__` in place of the dots, and this has not been exercised against a real provider.
- No model was run for any number in the docs. The evaluation command is ready for an operator's model.

## Tests

`cargo test -p sysora-coder` runs the unit tests, the dependency closure check (`tests/closure.rs`), the containment and audit checks (`tests/safety.rs`) and the model-free baselines (`tests/baselines.rs`). The last two use the namespace sandbox and the `python3` of the host, and say so when they skip. `scripts/coder-mutations.sh` applies the deliberate breaks of `crates/coder/mutations.tsv` one at a time and checks that the named test fails.
