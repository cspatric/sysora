# 0053. Forecasts read the retention tiers after the raw ring drops a point

- **Status:** Accepted
- **Date:** 2026-12-22
- **Deciders:** Project owner

## Context

The store keeps raw points in a ring per series and, for the metrics that can run out, two tiers of means: one minute for 24 hours and ten minutes for seven days. A forecast over a day or a week needs the tiers, because the ring holds a few hours at the sampling interval of the agent. The experiment E5 had shown that a robust line over six hours of one minute means has a median error of 1% to 3% against 9% to 44% for the shipped rule over 30 minutes of raw points. Reading a tier brings two risks: the coarser history may disagree with the raw one, and a tier may be chosen when the raw ring already holds everything, which gave a recorder with four hours of samples an answer of insufficient history.

## Decision

We will let a forecast rule choose its history with `history = "raw" | "tiered"` and `lookback`, with the defaults `raw` and six hours, and let `sysora predict` always read tiered. A tiered read uses the finest tier that covers the lookback, and only when the raw ring has dropped at least one point and its span is shorter than the lookback. Otherwise it reads the raw points. Tiers that are absent, suspended or not tracking the metric fall back to the raw points. A bucket in progress is used only after a third of it has elapsed, a window stops at the last interruption of the series, and the evidence of a finding names the resolution when a tier was used. The shipped rules keep `raw`, `least_squares` and their windows. A test requires a forecast over a day read from the minute tier to agree with the one from the raw points within 0.5%, and the measured differences are 0.034% over a day and 0.004% over a week from the ten minute tier. The lookback is bounded to 30 days, and the memory of the tiers does not change: 32 bytes per bucket with the series cap of the store.

## Alternatives considered

- **Switch the shipped storage rules to the tiers and the robust line now.** The synthetic fixtures favour it, and the 27 hour recording of a real server held no case that could show the gain or the harm, because nothing on it reached a limit in the next hour or the next six. A default is changed on a measurement of the thing it protects.
- **Always read the tier for a long lookback.** It costs the resolution of a young recording, which is the defect above.
- **Keep a longer raw ring.** The memory grows with the lookback and the interval, and the tiers already bound it.

## Consequences

- **Positive:** a day, or a week, of history is available to a rule without a new store, the answer says which history it used, and a young recorder is not penalised.
- **Negative:** a rule that reads a tier sees means, not extremes, so a short spike is smoothed. A series that is not in the list of tiered metrics reads the raw points whatever the rule says, and the finding does not say why unless the evidence carries a resolution.
- **Follow-ups:** decide the defaults of the storage rules on a recording that holds a real exhaustion, and add the tiers of the metrics that the pilot lists as candidates.
