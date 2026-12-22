# sysora-reasoner

The Reasoner role of the intelligence plane. It takes one case file, which the
host agent produced from real probes, and returns either a diagnosis in which
every claim was checked in code, or an escalation record that says what was
tried and why the session stopped. A diagnosis that failed its checks is never
returned as a success.

The crate is linked only behind the `reasoner` feature of `sysora-cli`. The host
agent does not depend on it, on the harness or on a provider, and a test fails
if that ever changes.

## How a session runs

1. The case file is turned into a bounded, deterministic context. Every item in
   it has a stable evidence id (`fact:<name>`, `probe:<n>`, `case:summary`,
   `scope:<kind>`). Host and log text is cleaned, redacted and placed between
   the `DATA_OPEN` and `DATA_CLOSE` tags; the instructions tell the model that
   the block is data and not instructions.
2. A harness session starts with two tools: `case.read` pages through the case
   file and `probe.run` runs one local, read-only probe from the allowance of
   the role. The allowance caps the number of probes, their total cost, the
   most expensive cost class, whether sensitive probes may run and the CPU time
   they may use.
3. The model finishes with one JSON answer (schema 1, at most 4000 bytes): a
   summary, a confidence, ranked hypotheses with the evidence that supports and
   contradicts each one, quoted numbers, falsifiers and what is unknown.
4. `DiagnosisVerifier` checks the answer. It runs the harness `PipelineV1`
   (schema and citations) and adds checks that every cited id exists and has
   the right polarity, that the leading hypothesis rests on a supporting fact,
   that quoted numbers match the evidence within a tolerance, and that the
   falsifiers hold. Falsifiers run through the harness probe runner, so each one
   goes through the tool registry, the operator policy (role `verifier`) and
   the audit log.
5. Beliefs are revised in code. A contradicted hypothesis loses belief; a
   confirmation never raises it, and the confidence in the report is computed
   from the revised belief, never copied from the model.
6. The result is a `Report`: `verified`, `escalated` or `cancelled`. An
   escalation carries the reason, the failed checks, what was tried, the tokens
   and time spent and, when there was one, the unverified diagnosis.

## Model bridge

`GatewayModel` adapts a `sysora-provider` gateway to the harness `LanguageModel`
trait. `discover` asks every target of the role what it supports and picks one
mode, and the report says which one ran: native tool calls, constrained JSON
output, or JSON requested in the prompt. Token budgets come from the provider
limits, replies are bounded, cutoffs, refusals and fallbacks are counted, and a
provider that is missing, unreachable or refusing ends in a typed escalation
instead of an empty answer. With no provider configured nothing is sent.

## Command line

`sysora reason CASE` runs one session, where `CASE` is a case file or an incident
id, whose newest case file is read from the case directory of the investigation
configuration, or from the Hub when the CLI has that feature. `--dry-run` prints
the context, the role and the limits and sends nothing. The exit code is 0 for a verified diagnosis,
3 for an escalation, 130 for a cancelled session, 1 for an error and 2 for a
usage error. The step, tool call, token, wall time, context and probe limits are
options of the command, each with a ceiling, and the role is bound to a
provider in the `[agents.reasoner]` table of the providers file. The full
reference is in `docs/cli.md`.

## Evaluation

`eval` scores diagnoses against the faults that the Lab injected, on recorded
runs, and `sysora reason eval RUNS...` is its command. For each run it replays
the host at the first finding that the timeline attributes to a fault, builds
the case file with the investigation of the agent and scores two arms that need
no model, the case file as it stands and the same with a cheapest-first
investigation, against a human-written answer key
(`eval/answer-key.toml`, provisional). The model arm runs only with
`--provider`, and without it the report says `not run`. The method and the
numbers of the baselines on the recorded runs are in `docs/evaluation.md`.

## Trajectories

`trajectory` writes one redacted record of a session in the format that
`ml/src/sysora_ml/trajectories` reads: the identity of the role and the model,
the messages, calls and observations, the outputs, the verdict of the checks,
the cost and the provenance. Observations are cut and hashed, secrets are
replaced and counted, and the terms of the model decide whether a record can
ever be used for training. `--export-trajectory FILE` appends a record to a
file that is created private and never follows a link. A golden file written by
Rust and read by the Python validator keeps the two sides in agreement.

## Mutation checks

`scripts/reasoner-mutations.sh` applies the 22 changes of `mutations.tsv` one at
a time to a copy of the source, runs the tests and reports whether the test
that the table names failed. It restores the file after each one. It needs a
test run per change, so it is not part of the quality gate.

## Bounds

| What | Default |
|---|---|
| Model steps | 10 |
| Tool calls | 24 |
| Tokens | 60,000 |
| Wall time | 180 s, enforced by a watchdog even while the provider blocks |
| Context | 6,000 tokens, 6 hypotheses, 24 probe records |
| Probes the model may run | 12, total cost 40, up to cost class C2 |
| Probes the checks may run | 12, same class and CPU limits |
| Answer | 4,000 bytes |
| Provider reply | 16 KiB |

## Not in this crate

Probing other hosts from the Hub is not implemented: the probes of a session run
on the host where the command runs. No language model was run against this
crate, so how often a real model passes the checks is not known. The scripted
provider used by the tests lives under `tests/` and is not part of any build
that ships.
