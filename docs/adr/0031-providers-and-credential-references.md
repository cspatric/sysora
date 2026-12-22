# 0031. Providers, roles and credential references in a strict providers file

- **Status:** Accepted
- **Date:** 2026-12-18
- **Deciders:** project owner

## Context

[ADR 0013](0013-host-and-intelligence-planes.md), [ADR 0014](0014-reasoning-separate-from-execution.md) and [ADR 0015](0015-model-providers-data-classes-and-egress.md) decided that models are reached through one provider trait, that every request passes an egress gate and that credentials are never values in a file. [ADR 0019](0019-interactive-setup-in-the-cli.md) left providers, credentials and roles to milestone I0. This ADR records how they are configured and how a credential is named and read.

The host agent reads `sysora.toml` and must stay free of provider code and of credentials. A provider file that shared the agent's file would make every host agent parse, and so link, the provider schema.

## Decision

- **A separate file.** Providers and roles live in `providers.toml`, strict TOML like `sysora.toml` ([ADR 0009](0009-toml-configuration.md)): an unknown key is an error. It is read only by builds with the `intelligence` feature of `sysora-cli`. The host agent never reads it. The search order is `--providers PATH` or `SYSORA_PROVIDERS`, then the user file, then `/etc/sysora/providers.toml`. Root does not read the user file, so a root-run command cannot be steered by a file in a home directory.
- **Schema.** `[providers.NAME]` has a `kind` (`openai`, `ollama`, `anthropic`, `bedrock` or `gguf`), a `class` (`local`, `private` or `external`), a `model`, kind-specific fields and optional `max_sensitivity`, `timeout_seconds`, limits and a `[providers.NAME.capabilities]` table. `[agents.ROLE]` names a provider, optional model, token budgets and an ordered `fallbacks` list. Names are `[a-z0-9][a-z0-9_-]{0,47}`.
- **The class has no default.** A provider without a `class` is refused. A data class that is chosen by omission is not a choice. The sensitivity ceiling follows [ADR 0015](0015-model-providers-data-classes-and-egress.md) and can only be lowered.
- **A credential is a reference.** The accepted forms are `env:NAME`, `file:/absolute/path` and `credential:NAME`. `credential:NAME` names a file in the directory that the `CREDENTIALS_DIRECTORY` variable points at, which is how systemd hands a credential to a service; the directory must be absolute and closed to group and others. A literal key in the file, or given to `--api-key`, `--access-key-id`, `--secret-access-key` or `--session-token`, is refused with an error that names the key and points at the references. The error never contains the value.
- **No command-like reference and no keyring.** A reference that looks like a command is refused. `keyring:` and `aws:` are not supported, and the AWS credential chain is not implemented: Bedrock takes three references (`access_key_id`, `secret_access_key` and an optional `session_token`). A pasted key in the interactive setup is read without echo ([`sysora-prompt`](../../crates/prompt/README.md)), written to a file readable by its owner only, in a `credentials` directory next to the providers file, and referenced as `file:`.
- **Secrets are values that do not print.** `sysora-secret` holds the bytes. Its `Debug` and `Display` show nothing, the memory is zeroed on drop, only the crates that must send a key read the bytes (a test lists them) and `harden_process` sets the core size limit to zero and marks the process not dumpable, so that it cannot be attached to by a process of the same user, before a command resolves a secret.
- **Fallback is stricter than ADR 0015 item 6.** A fallback that is more external than the primary is always refused, with no way to allow it in the file. A refusal by the egress gate ends the call: it is never retried on another provider.
- **No cleartext credential on the network.** A credential is not sent over `http://` to a host that is not a loopback address. There are no redirects, no proxy support and no private certificate authority option.

## Alternatives considered

- **Add `[providers]` to `sysora.toml`.** The host agent would have to parse and carry the schema, and its file would hold material that does not belong on a monitored host. Not chosen.
- **A literal key allowed with a warning.** A warning is read once and the file is copied for years. Refused instead.
- **The system keyring.** It needs a D-Bus session or another daemon that a server does not have, and it adds a dependency tree to every build. Not built. Typed keys go to a private file.
- **The AWS credential chain.** It is a large surface (profiles, SSO, instance metadata) that would have to be reimplemented or linked from an SDK. Not built. Bedrock uses the same references as every other adapter.

## Consequences

- **Positive:** the host agent is unchanged, a secret cannot enter a file by accident, and the same rules apply to every adapter because they are checked once, at load.
- **Negative:** instance roles and profiles of AWS are not usable yet, and a user who wants the keyring has to wait.
- **Follow-ups:** the operator policy of [ADR 0018](0018-operator-authority-in-a-policy-file.md) is out of scope here and still Proposed. Pattern and entropy scanning of prompts and pseudonymization of identifiers are not built.
- **How it was verified:** unit and property tests of the references, the secret type and the file schema, and integration tests of the commands. They check that neither a literal key given on the command line nor one in the file, nor an environment value, appears in any output. **Verify:** nothing here was run against a real cloud account.
