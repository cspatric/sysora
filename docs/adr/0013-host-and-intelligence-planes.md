# 0013. Host plane, intelligence plane and execution plane

- **Status:** Proposed
- **Date:** 2026-12-11
- **Deciders:** Project owner

## Context

The v0.1 agent is small because of what it leaves out: it has no async runtime, no HTTP or TLS stack, no model client and no parser for source code. It measures about 5 MiB resident and 3.5 MB on disk, and [ADR 0004](0004-host-model-memory-budget.md) and the [budgets](../budgets.md) are written around that.

The new direction needs a lot that does not fit there: model providers with TLS and streaming, a harness with session storage, a tool engine, code intelligence with syntax parsers, a sandbox runner for untrusted code, MCP in both directions, and later an executor with privileges. It also needs that code to be kept away from the places where authority lives. Linking it all into the per-host agent would make every monitored machine carry a model client, a code parser and a large dependency tree, and would put credentials for model providers next to a process that reads `/proc`.

## Decision

We will split the system into three planes, which are different build artifacts and not only different modules.

1. **The host plane** is the per-host agent: collectors, store, evaluators, compact models, the entity graph, the host agents and their typed read-only probes. It has no model provider, no harness, no code parser and no sandbox. It speaks to the Hub through a narrow typed protocol.
2. **The intelligence plane** runs where the operator chooses, on the Hub or on a workstation or runner. It holds providers, credentials, the harness, the tool engine, code intelligence, the Coder and MCP. It has no authority over infrastructure. It cannot execute an action on a host.
3. **The execution plane** is the policy engine, the executor and the sandbox runner. It is small, it reads no model text, and its dependency list is closed.
4. The planes meet only through two crates: `sysora-protocol` for records and probes, and `sysora-tool` for the tool trait. [Modules](../modules.md) turns this into crates, layers and rules, and a test in CI enforces them.
5. The host binary has a dependency and size budget that CI checks. A change that grows it needs an ADR.

## Alternatives considered

- **One binary with everything behind feature flags, installed everywhere.** Rejected as the default. A flag removes code from the build, but the artifact that most operators install would still be the large one, and the safe configuration would depend on every operator choosing the right flags. Features still exist inside each plane for optional adapters.
- **Put the harness in the host agent so each host reasons on its own.** Rejected. It multiplies model credentials and cost per host, breaks the footprint budget, and makes a compromised host a holder of provider access.
- **A separate repository per plane.** Rejected by [ADR 0005](0005-single-monorepo-under-apache-2-0.md). Changes to the protocol and the tools cross the planes and belong in one pull request.
- **A microservice per component.** Rejected as premature. The planes are processes only where authority or footprint requires it.

## Consequences

- **Positive:** the host agent keeps its budget and its small attack surface. Credentials for providers and repositories live only on the intelligence plane. The code that can act on a system can be reviewed on its own, with a dependency list that a test keeps closed.
- **Negative:** more artifacts to build, sign, version and document, and a protocol to keep compatible across versions. A feature that needs both planes needs a protocol change first.
- **Risks:** the two planes drift in what they believe about a tool or a record. Mitigated by the golden-file tests on both contracts and by the schema version in every record.
- **Follow-ups:** whether the host and central artifacts share one command line with features or ship as separate programs is open in the [agent runtime](../agent-runtime.md#open-questions). The wire protocol needs its own ADR before M10, as already planned in the [ADR index](README.md#still-open).
