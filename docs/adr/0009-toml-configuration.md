# 0009. TOML configuration with strict keys and per-key defaults

- **Status:** Accepted
- **Date:** 2026-12-11
- **Deciders:** Project owner

## Context

The original specification (`Sysora.md`) sketches the agent configuration in YAML and says that the sketch is illustrative. The observer agent needs a real format. What it has to satisfy:

- A typo must not silently change behavior. In a monitoring agent a misspelled key can mean a rule that never fires, and nobody notices until the incident.
- An empty or missing file must work. A container has to start with no configuration, and every key needs a safe default.
- The file is written by people and by templates (a ConfigMap, a configuration management tool), so it has to be readable, typed, and hard to get wrong by indentation.
- Rules are lists of records with many fields, such as a metric, two limits and a duration. The format must express them without noise.
- The agent, `sysora config check` and `sysora config show` must agree on one schema, and that schema should be defined once.
- Reading the file must not execute anything.

## Decision

The configuration is a **TOML** document, deserialized into Rust types by `serde`.

- **File selection.** `--config <PATH>` or `SYSORA_CONFIG` names the file. Without either, `/etc/sysora/sysora.toml` is used when it exists, and the built-in defaults otherwise. An explicit path that cannot be read or parsed is an error. Amended on 2026-12-14: the search gained a user file, see [Later change](#later-change).
- **Per-key defaults.** Every key has a default, and an empty document equals the default configuration. A file lists only what it changes.
- **Strict keys.** An unknown key is an error at every level: tables, sink entries and rule entries. The error names the key and its position. The model manifest is the one exception, because it is written by a different tool and has to stay readable by older agents (see [observers.md](../observers.md#the-model-pack)).
- **Plain values.** Durations are strings such as `"10s"` or `"2m"`. Enumerations are lowercase strings. Lists are TOML arrays and arrays of tables.
- **Lists replace, rules add.** A list that is set, such as `collectors.enabled` or `include_fstypes`, replaces the built-in list. Custom rules are added to the default rules, `defaults = false` drops the default set of one detector, and `disable` removes default rules by id.
- **Validation before start.** The agent validates the whole document before it starts. It rejects an interval under 1 second, a `stale_after` under three intervals, a store with no series, an empty sink path, a zero rotation size, an empty status path, a zero model budget while models are enabled, an unknown log level, and any invalid observer rule. `sysora config check` runs the same validation and exits 1 on a problem.
- **No templating.** The file has no includes, no environment-variable interpolation and no conditionals. Generate the file outside the agent when a deployment needs variation.
- **Restart to apply.** Changing the file needs a restart. Reload on SIGHUP is Conceptual.

[configuration.md](../configuration.md) is the reference for every key.

## Alternatives considered

- **YAML**, as in the sketch. It is familiar from Kubernetes. Against it: implicit typing turns `no`, `on` and some version numbers into other types, indentation errors are easy to make in a ConfigMap and often still parse, and the format carries features (anchors, merge keys, tags) that a security-sensitive parser does not need. TOML has none of these problems, and its arrays of tables fit rule lists well.
- **JSON**. Strict and universal. It has no comments, no trailing commas and no duration type, and it is tiring to edit by hand. JSON stays for what machines read: records on stdout and the status file.
- **Flags and environment variables only.** Fine for a few scalars (the config path already has an environment variable) but a rule list does not fit.
- **A scripting language for configuration** (Lua, Starlark). Powerful, but reading the file would run code, and the schema could not be checked before start.
- **Silently ignoring unknown keys**, which is the serde default. It tolerates a file written for a newer version, and it also hides every typo. We chose the typo protection.

## Consequences

- **Positive:**
  - A misspelled table or key stops the agent at start with an error, instead of leaving a rule unconfigured.
  - The schema is the Rust types. There is one definition of every key and default, `sysora config show` prints the effective configuration as TOML, and a test checks that the default configuration survives a round trip.
  - TOML has no implicit typing, and indentation carries no meaning.
- **Negative:**
  - TOML is less common than YAML in Kubernetes. A ConfigMap carries it as a string, for example `sysora.toml: |` followed by the document.
  - Strict keys make a file for a newer version fail on an older binary. Upgrade the binary before the file, and keep the two in step.
  - There is no schema version key in v0.1. A change that removes or renames a key is a breaking change, and has to say so in the changelog.
  - Without includes or interpolation, a long rule list lives in one file.
- **Follow-ups:**
  - **YAML in older documents is superseded.** The sketch in `Sysora.md` is kept as the record of the original proposal. In the documents that this change covers, the two YAML examples were replaced: `docs/security.md` ("Illustrative default configuration") and `docs/distribution.md` (the Reasoner settings). Both now use TOML and are marked Conceptual, because the keys they show belong to the Hub, the Reasoner, the privacy controls and the remediation executor, none of which exist yet.
  - **Key names that differ from the sketch and from older ADRs.** `sample_interval` is `agent.interval`. `telemetry_budget_mb` has no key, because bounded memory comes from `store.capacity_per_series` and `store.max_series`. The model budget is `models.memory_budget_mb`, while [ADR 0004](0004-host-model-memory-budget.md) calls it `models.host_budget_mb`. That ADR is accepted and is not edited. The implemented name is the one in [configuration.md](../configuration.md#models).
  - Decide whether to add a `schema` key once the keys settle.
  - Consider generating a JSON Schema from the Rust types, for editor validation (Conceptual).
  - Reload on SIGHUP (Conceptual) needs its own decision about which keys can change while the agent runs.

## Later change

**2026-12-18.** The follow-up about a JSON Schema is done, see [ADR 0043](0043-distribution-trust.md) for the sibling work and [configuration.md](../configuration.md#checking-a-configuration) for the result: the schema is generated from the Rust types with `schemars` behind a `schema` feature, committed, embedded in the binary, printed by `sysora config schema`, and checked for drift by a test. The decision above is unchanged.

**2026-12-14.** The file selection above gained a user file, which [ADR 0019](0019-interactive-setup-in-the-cli.md) proposes and the command line implements. Without `--config` or `SYSORA_CONFIG`, the first file that exists of these is used: `$XDG_CONFIG_HOME/sysora/sysora.toml` or `~/.config/sysora/sysora.toml`, which root never reads, and then `/etc/sysora/sysora.toml`. With none of them, the built-in defaults apply. A file that exists and cannot be read or parsed is an error, and the search does not go on to the next file. The rest of this decision stands, and the text above is kept as it was written, except for the pointer to this note.

**2026-12-18.** Reload on SIGHUP, which the follow-ups above left open, is decided in [ADR 0024](0024-configuration-reload.md). The agent reads the file again when it receives SIGHUP, validates all of it, applies the tables that can change while it runs, and keeps the last good configuration when the new one is rejected. `agent`, `paths`, `store`, `collectors`, `status`, `recorder` and `logging` still need a restart. The text above is kept as it was written.
