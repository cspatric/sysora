# 0056. A diagnosis is a set of claims that are checked, and a failure is an escalation

- **Status:** Accepted
- **Date:** 2026-12-22
- **Deciders:** Project owner

## Context

A language model states things with the same confidence whether or not the evidence supports them. The first version of the verifier in the harness checks that an answer fits a schema and that what it cites was observed, which is not enough for a diagnosis: an id can exist and say the opposite of the claim, a number can be quoted wrongly, and a hypothesis can have no probe that could prove it wrong. The principles of [ADR 0010](0010-principles-for-autonomous-operation.md) say that a model holds no authority and that untrusted content is data. A diagnosis that failed and is shown as if it passed would be the worst result, and so would an empty success when the provider is down.

## Decision

We will ask the model for one typed answer, a JSON object of schema 1 with at most 4,000 bytes, and treat each part as a claim. `DiagnosisVerifier` runs the checks of version 1 of the pipeline (schema, citations that were observed) and adds that a supporting id carries a fact that the likelihood table says supports the mechanism and none that contradicts it, that a contradicting id contradicts it, that the leading hypothesis cites a supporting fact, that every quoted number is in the evidence it names within 0.5%, and that the leading hypothesis offers a falsifier when probes are allowed. Each falsifier is run on the host through the harness probe runner as the role `verifier`, so it goes through the registry, the policy and the audit like any call. A leading hypothesis that its probe contradicts fails the answer, a contradicted alternative loses belief and a probe that cannot observe the fact is inconclusive and not a pass. Beliefs are revised in code: a contradiction lowers them by a factor taken from the likelihood table and nothing raises them, and the confidence in the report is computed from the revised belief, capped by the confidence that the model stated and by low when no falsifier held. An answer whose leading mechanism is `undetermined` passes and is an escalation. The result of a session is `verified`, `escalated` or `cancelled`, with the exit codes 0, 3 and 130. An escalation has a reason from a closed list, the failed checks, what was tried, the tokens and time spent and a flag when it carries a diagnosis that failed. A deliberate break of each rule is tried by `scripts/reasoner-mutations.sh`, and a test must fail for it.

## Alternatives considered

- **A second model as judge.** It costs tokens, is not deterministic and can be talked into passing a wrong answer by the text of the answer.
- **Trust the stated confidence.** A model that is wrong is not less confident for it.
- **Return a failed diagnosis with a warning.** A reader who skips the warning reads an unverified claim as a result. The record keeps the failed diagnosis and labels it, and the status is an escalation.
- **A score and a threshold.** It hides which claim failed, and a threshold is a choice that no evidence has yet informed.

## Consequences

- **Positive:** every verified claim has evidence behind it that code looked at, a failure says which check failed, and the checks cannot be argued with. The mutation checks keep them from being weakened without a test noticing.
- **Negative:** the checks are strict and will refuse some true diagnoses, which become escalations. What counts as support is the likelihood table, which is written by hand and not calibrated on real incidents, so a verified diagnosis is a claim that agrees with the table and the probes, not a proof.
- **Follow-ups:** measure the false refusals and the false accepts of a real model, and calibrate the table.
