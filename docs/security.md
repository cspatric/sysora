# Security and remediation

> Proposal. The controls below are requirements for the design; none is implemented yet.

## Autonomy levels

| Level | Name | Behavior |
|---|---|---|
| **L0** | Observe | Collect and report only. **Default.** |
| **L1** | Predict | Forecast risks and failures. |
| **L2** | Recommend | Propose actions to a human. |
| **L3** | Execute with approval | Perform an action after explicit human approval. |
| **L4** | Execute autonomously | Perform only strictly pre-authorized actions. |

Autonomy is progressive and opt-in. Moving up a level is a deliberate configuration change.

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

- gRPC/Protobuf over **mTLS**.
- Per-host identity, revocation and authentication.
- **Tenant isolation.**
- Idempotent retries and bounded queues to limit abuse of the pipeline.
- Webhooks, Slack, Teams and email are optional and require authentication, retries and redaction.

## Privacy

- **No external upload by default** (`privacy.external_upload: false`).
- Secret redaction on by default (`privacy.redact_secrets: true`).
- No request bodies or sensitive payloads are captured by default.
- An external LLM API is used only when explicitly configured.

## Distribution security

- No heavy model download and no privileged service installation during `npm install`.
- Models are pulled **explicitly**, from a **pinned revision**, with hash/signature verification.
- Systemd installation requires user authorization and uses a **dedicated user**.
- Prefer signed artifacts and CI with OIDC / trusted publishing.
- The npm `bin` entry is a minimal JS wrapper that forwards arguments via `spawn` **without a shell**.
- Support offline installation with a cache, and a clear uninstall.

## Illustrative default configuration

```yaml
agent:
  mode: observe
  sample_interval: 10s
  telemetry_budget_mb: 32
  hub_endpoint: null
privacy:
  external_upload: false
  redact_secrets: true
remediation:
  enabled: false
  require_approval: true
models:
  predictor: local-onnx
  reasoner: disabled
```

This is an illustration of intended safe defaults, not a finalized schema.

## Threat model topics to develop

- Prompt injection through logs, code comments and commit messages.
- Compromised or impersonated host identity; certificate revocation.
- Poisoning of training data and of federated updates (future).
- Policy bypass through crafted action parameters.
- Sandbox escape when building or testing untrusted code.
- Denial of service through incident storms or inference exhaustion.

These should be expanded into a dedicated threat model and covered by security tests before any L3/L4 capability ships.
