# 0052. One forecasting core serves the detectors and `sysora predict`

- **Status:** Accepted
- **Date:** 2026-12-22
- **Deciders:** Project owner

## Context

The forecast rules of the agent estimated the time to a limit with a least squares line or a Theil–Sen line, and each answered with one number, or with a range that the first experiment (E5) could not show to cover. A command that forecasts from a recording has to give the same numbers as the agent, and has to say why when it has none. Two codes for the same job would drift, and the first numbers of E5 were already affected by a defect: the lag-one autocorrelation that widens the slope range was computed on residuals that had been sorted by value, which gave a correlation near 0.95 for every series and a slope range about six times too wide.

## Decision

We will keep one forecasting core in `sysora-observers`, module `trend`, and make the detector path and `sysora predict` call it. The core fits a Theil–Sen line on at most 128 buckets of the window, each the median of equal slices, and states the 80% range of the slope with the autocorrelation taken on the residuals in time order. The time to the limit is a median with an earliest and a latest edge that combine the slope range with the uncertainty of the level, and the value at the horizon has its own range. A damped trend, fitted by a grid search on at most 128 cells, answers when the series slows down. A daily profile of 24 hourly bins is applied only when the window holds two full days with three points in every bin and the profile explains the series, and it is estimated twice, once against the line and once against the line of the deseasonalised series. A series that is flat, a slope range that includes zero, a series that moves away from the limit and a limit beyond the horizon are answers, and so are the cases without a number: `insufficient_history`, `series_reset`, `gap_too_large` (also when the newest point is older than the gap factor allows) and `not_finite`. Each result carries its method, its window, its number of samples, the slope with its range, the time as a range, and a confidence label of high, medium or low. The label comes from the relative width of the range, the effective number of samples, and one step down for each of: a series that accelerates, a level that misses the newest points, and a time more than three windows ahead.

## Alternatives considered

- **Keep the estimators of the detectors and write another one for the command.** The two would give different numbers for the same series, and the command would prove nothing about the agent.
- **Use a time series library.** The seasonal and state space models in the available crates are heavier than the agent budget, do not state the basis of their intervals in a way that can be tested here, and add dependencies to a library that otherwise has none for this.
- **Fit an exponential or logistic model.** A saturating curve is covered by the damped trend, but an exponential growth cannot be told from a line over a short window, and a second family would have to be selected by the data it is judged on. The backtest reports the exponential class as the case that the core does not solve.

## Consequences

- **Positive:** a number printed by `sysora predict` is a number the agent could have raised, and a randomized test over 300 series checks that the detector path and the core give the same median and the same range to a relative 1e-9. Every non-answer is a typed state with tests. The corrected autocorrelation narrows the slope range, and the backtest measures the result instead of assuming it.
- **Negative:** the interval is conservative on a clean line, where the truth fell inside it in 95% of the synthetic cases against a target of 80%, because the early edge pairs the fastest slope with the nearest level. It is far too narrow when the model is wrong: on exponential growth the time to the limit was inside the range in none of the cases. The confidence label orders the median error, not the coverage, and is not a probability. A level step inside the window is read as a slope.
- **Follow-ups:** a log-linear model for accelerating series, a change point rule for level steps, and a recalibration of the range by a measurement on the traces of more hosts than one.
