# sysora-cognition

Bounded investigation of a host fault. When something is wrong, the agent has a list of mechanisms that can cause it, a set of read-only probes from `sysora-probes`, and a budget. This crate decides which probe to run next, updates what it believes, and writes a case file.

```text
Sentinel ──▶ Cartographer ──▶ Investigation ──▶ CaseFile
 (admits)     (scope from        (blackboard, policy,
               the graph)         probes, budgets)
```

- **Mechanisms, not applications.** The hypotheses are 11 generic mechanisms (cgroup memory limit, global reclaim, CPU run queue, CPU throttling, device saturation, cgroup I/O throttling, descriptor, task, disk space, inode and connection tracking exhaustion) and `undetermined`, which always keeps a non-zero belief. A test fails if a hypothesis or fact name contains an application, framework or product name.
- **Evidence is a set of facts** that a probe result either shows or does not, such as `cgroup_memory_near_limit` or `filesystem_full`. A denied, absent or raced probe gives no fact, so unknown stays unknown.
- **The likelihood table is hand-set** (`TABLE_VERSION` 1). Each number says how likely a fact is when a mechanism is the cause. They are judgement, they have not been calibrated on real hosts, and the case file says so.
- **Beliefs** are a naive Bayes posterior over the mechanisms with a uniform prior. Each hypothesis lists the facts that support it, those that contradict it and those that would falsify it.
- **Policies.** `InformationGainPerCost` picks the probe with the largest expected entropy reduction divided by its cost weight. `FixedOrder`, `RandomOrder` and `RunEverything` are the baselines.
- **Budgets.** At most 250 ms per probe call, 2 s of thread CPU per investigation, 60 s of wall time, 32 probe calls, and a pace that keeps the investigation under 10% of a core. Settings are `InvestigationSettings`, off by default, strict, validated.
- **Risk.** Probes that can reveal file names or log lines are `ReadOnlySensitive`. They are not offered unless `allow_sensitive` is set.
- **Case file.** `CaseFile` is JSON with a schema number, at most 65,536 bytes, with the leading mechanism, the beliefs, the evidence, every probe call with its state, cost and provenance, the budget used and the known limitations.

## Limits

- Counters such as memory events or throttled periods are read once, so a past event and a current one look alike.
- Facts are assumed independent given the mechanism. Two mechanisms at once are not modelled: the posterior spreads over them.
- The thresholds (90% of a limit, 10% pressure, 95% of a filesystem) are fixed constants.
