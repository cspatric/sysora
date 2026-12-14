# 0011. Explicit data quality and a capability registry

- **Status:** Accepted
- **Date:** 2026-12-11
- **Deciders:** Project owner

## Context

[ADR 0010](0010-principles-for-autonomous-operation.md) requires that unsupported collectors, missing data and insufficient history are represented and never replaced by a default. The v0.1 code does not do this at the level of a metric or a value.

- A `Sample` carries one `f64` and nothing else (`crates/telemetry/src/sample.rs`). Absence is implicit: no sample was produced, and nobody can tell why.
- Health exists only per collector. `CollectError::Unsupported` marks the whole collector `Unavailable` (`crates/collectors/src/set.rs`). A metric that is unsupported while its collector is healthy has no representation.
- The consumers go quiet. `ModelObserver` returns nothing when a window is too short, and the forecast observer does the same below `min_points`. A consumer cannot tell "all is well" from "I could not judge".
- One value is wrong in the opposite direction. The kernel documents that system-level CPU `full` pressure is undefined and is reported as zero for compatibility. The pressure collector publishes it as `pressure.full_avg10{resource="cpu"}` with value 0, which reads as a measurement ([PSI documentation](https://docs.kernel.org/accounting/psi.html)).

The cost of the fix is bounded by one constraint. A point is 16 bytes, and the store holds 4096 series of 360 points by default. A quality field on every sample would grow that by half to carry information that is almost always "ok".

## Decision

We will carry quality out of band and keep the numeric points lean.

1. **A capability registry.** Every source declares the metrics, events and entity kinds it can produce. The registry holds one state for each capability: `Available`, `Degraded`, `Unsupported`, `Denied`, `Disabled` or `Stuck`. Each state except `Available` has a reason and the time of the last change. `sysora doctor`, `sysora status` and the records expose it.
2. **Series state.** Each series has a state next to its points: warming (with the points it has and needs), live, stale since a time, or interrupted by a gap or a counter reset.
3. **Window queries that cannot be mistaken for silence.** The window and statistics APIs return `Ready`, `Insufficient { have, need }` or `Unavailable { reason }` and not an `Option`. Evaluators and models report an insufficient or unavailable input as a counted, visible outcome.
4. **Rates never invent a zero.** The first sample of a counter, a counter reset and a wrap produce no point. They interrupt the series and increment a counter on it.
5. **Undefined kernel fields are not emitted.** A field that the kernel documents as undefined in a context is skipped, and the capability registry records it as `Unsupported` with the documented reason.
6. **Records carry the quality of their inputs.** A finding lists any input that was not `Available` or live when it was raised, with the reason.

## Alternatives considered

- **`NaN` as a missing marker.** Rejected. The store already rejects non-finite values, and a marker cannot say why.
- **`Option<f64>` or a status field in `Sample`.** Rejected. It adds memory to every point and still carries no reason.
- **A quality byte on every point.** Rejected for memory: 24 bytes instead of 16 per point, about 11 MiB more at the default limits, for information that is almost never needed.
- **Keep the current behavior and document it.** Rejected. It is the silent failure the direction forbids.

## Consequences

- **Positive:** consumers can distinguish healthy from blind. The status output can say which signals the host cannot provide. Models and agents can condition on what is unknown. The zero for CPU `full` pressure disappears.
- **Negative:** the window and statistics APIs change, and that touches `event-engine`, `observers`, `models` and `agent`. Every evaluator needs a defined outcome for each state. Tests multiply, because each state is a case.
- **Implementation:** the capability registry and its six states, the series states, the window results, honest handling of every state in the detectors and the model observer, the record header and the status output are implemented, with tests. The registry cost per round has not been measured. Findings carry the windows they rest on, with the interruption that cut a window short, but they do not yet list an input whose capability was degraded or denied, so point 6 is only partly done.
- **Follow-ups:** the milestone that implements this is M0 in the [roadmap](../roadmap.md). The registry's states and reasons need a stable vocabulary before the record schema is versioned. Check on the first measurement that registry updates cost no more than a few microseconds per round.
