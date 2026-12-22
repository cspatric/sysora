# 0058. Diagnoses are scored on recorded Lab runs against two baselines that need no model

- **Status:** Accepted
- **Date:** 2026-12-22
- **Deciders:** Project owner

## Context

Experiment E10 asks whether a case file makes a Reasoner more accurate and more honest than a raw dump, and how often the local layer resolves a case without one. The Lab injects known faults and records the host, with the timeline of the faults and the findings that the agent raised. The language model arm cannot run on the development host, which has no model that the project may use, so any number from it would have to be invented. The recordings hold the series that the collectors wrote and not the counters that some probes read: no throttle counters, no descriptor counts and no per-process data. The vocabulary of the case file has twelve mechanisms, and several Lab faults, such as a network delay or a hung mount, are outside it.

## Decision

We will score diagnoses with `sysora reason eval`, on recorded runs, and report aggregates. For each run it takes the first raised finding that the timeline attributes to a fault (inside the window of the fault, in a domain that the fault declares, and outside the known conditions that the timeline lists), or the first finding outside the known conditions in a run without a fault, replays the host at that moment from the recorded series, with the cgroup or mount of the finding as the scope, builds the case file with virtual clocks so that the result is deterministic, and scores arms against a human-written, versioned answer key. The key lists, for each Lab fault, the mechanisms that count as right, whether the fault can be seen in the data that a recording holds, and why. A fault with no mechanism in the vocabulary makes abstaining the right answer, and a control run makes it right too. Each case is correct, wrong or missed, and the report counts abstentions, escalations, unsupported claims, probes and their cost, in four groups: observable faults, unobservable faults, faults outside the vocabulary and controls. Two baselines need no model: the case file of the shipping policy as it stands, and the same with an investigation that always runs the cheapest probe first, a rule written against the public policy trait of the cognition crate, which has none. A baseline answers with the leading hypothesis of its case file only when the investigation stopped confident. Otherwise it does not answer and the case counts as escalated, because the local layer would hand it to the Reasoner, so a baseline is never charged with a guess that it did not claim, and the share of cases that the local layer resolves is measured on the way. The model arm runs only when a provider is named, and the output says `not run` otherwise. A run that has a fault with no entry in the key, or that has no finding to investigate, is skipped and listed with the reason. The command reads the recordings and writes nothing, and its output carries run names and counts, never paths, labels or host names from them.

## Alternatives considered

- **Only a model arm.** It cannot run here, and a table of numbers that was not measured is the opposite of the project's rule.
- **Score the text of an explanation.** The metric is the mechanism, against a fault whose cause is known.
- **Fill in the counters that a recording does not hold.** A value that was not recorded stays absent, and the case file's own rule of recording an absent counter as a fact that does not hold applies, which the report says.
- **Take the key from the Lab catalog.** Its names describe how a fault is injected, not which mechanism of the vocabulary shows in the data, so a person has to decide.

## Consequences

- **Positive:** the harness is ready for the model arm with one flag, the baselines are measured on real recordings, and an honest floor exists for any model to beat.
- **Negative:** the key is a judgment that one person wrote and nobody reviewed, and the numbers depend on it. The replay misses what recordings do not hold, so faults whose evidence is a throttle counter, a descriptor count or a process are scored as unobservable. The baselines read the facts of absent counters as false.
- **Follow-ups:** run the model arm with a provider that the project may use, review the key, and repeat on recordings from other hosts and on a held-out split.
