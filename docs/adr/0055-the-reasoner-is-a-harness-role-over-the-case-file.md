# 0055. The Reasoner is a harness role over the case file, linked only behind a feature

- **Status:** Accepted
- **Date:** 2026-12-22
- **Deciders:** Project owner

## Context

The investigation of the host agent ends in a case file: hypotheses with beliefs, the evidence behind them, the probes that ran and what the host could not provide. Roadmap item I3 asks for a Reasoner that reads it with a language model, falsifies its own hypotheses with the host probes and either gives a diagnosis that was checked or says that it could not. The layering rules keep the harness and the providers out of the host agent, and the agent must stay a small process that makes no network call. The harness has no provider dependency, and the case file did not say which cgroup, mounts or process an investigation was about, so a probe could not be run again from it.

## Decision

We will build the Reasoner as the crate `sysora-reasoner`, a role of the harness. The role is data: instructions, two tools (`case.read` and `probe.run`), session limits, a probe allowance and a context budget. A session driver opens a harness session with the role, a deterministic context built from the case file, and the operator policy and the audit chain that every harness call already goes through. The crate is linked only by `sysora-cli` behind the cargo feature `reasoner`, which includes `harness` and `intelligence`, and a test fails if the dependency closure of the host agent or of the default command line gains the harness, a provider or the Reasoner. The case file gains an additive `scope` (cgroup, mounts, process) that old files do not need, so that the probes can run again on the same entities. `sysora reason` is the command. The role adds no key to `sysora.toml` or to `providers.toml`: it uses `[agents.reasoner]`, and its limits are options of the command, so that a run states what it was allowed to spend. Probes run on the host where the command runs.

## Alternatives considered

- **Put the role in `sysora-harness`.** That would put the provider crates in the closure of every user of the harness.
- **Put it in the host agent.** The agent would link a model client and the harness. The host plane has none of them on purpose.
- **Run it on the Hub only.** The Hub has no way to run a probe on a host today, so nothing could be falsified. This remains open for later.
- **Let the model choose probes inside the investigation loop.** The loop is deterministic, bounded and measured by E9. A model inside it would make its budgets depend on a provider.

## Consequences

- **Positive:** the host agent is unchanged and a test says so. The Reasoner reuses the registry, the policy, the audit chain, the session log, the budgets and the cancellation of the harness, and adds none of its own.
- **Negative:** one more crate, and probes that describe only the host where the command runs. A case file from another host can be read, and its probes would describe the wrong host.
- **Follow-ups:** probing other hosts from the Hub, which needs a per-host authority and an audit across the two, and a run against a real provider, which nothing here did.
