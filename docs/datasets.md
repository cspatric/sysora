# Dataset cards

A dataset card says where a dataset came from, what is in it, how it was split, what it lacks and under which license it can be used. `sysora-ml card` validates a card with code, so a card that lies about its own counts or leaks a private address fails.

**Status.** The format, the validator and the renderer are implemented and tested on synthetic cards. No language model was trained in this repository with these pipelines, nothing ran on a GPU, and no real dataset has a card yet. The two example cards describe no real host and no real repository. The general model, the Reasoner, is the owner's own work and is not trained by anything described here.

## Two kinds

A card is a TOML file with `schema = 1` and a `kind`. The example cards are `ml/tests/fixtures/cards/traces.toml` and `ml/tests/fixtures/cards/trajectories.toml`. Tests validate and render both.

| Kind | Describes | Kind specific keys |
| --- | --- | --- |
| `traces` | Host telemetry, recorded or synthetic | `runs`, `run_count`, `fault_free_runs`, `[recording]`, `[[host_class]]`, `[[fault]]`, `[splits]` by run name |
| `trajectories` | Agent trajectories, see [the trajectory record](agent-runtime.md#the-trajectory-record) | `purpose`, `trajectories`, `[[generator]]`, `[[repository]]`, `[[incident]]`, `[gates]`, `[redaction]`, `[splits]` by repository and incident |

Both kinds share these keys: `name`, `version`, `created` (an ISO date), `description`, `license`, `source` (`lab`, `real` or `synthetic`), `privacy` (a statement) and `known_gaps`.

A fully synthetic dataset sets `source = "synthetic"` and adds a `[synthetic]` table with the `generator` description and the `seed`. A recorded Lab dataset lists its runs, its host classes, the injected faults with their domains and run counts, the recording interval, and the splits by run name.

## What the validator checks

- Required fields exist, unknown keys are rejected, and every text has a bounded length.
- The license is an SPDX expression or `LicenseRef-*`.
- Dates are ISO dates and counts are non-negative integers.
- For traces: `run_count` equals the number of runs, every run is either injected with a fault or listed in `fault_free_runs` and never both, every fault names member runs, mechanisms and host class names are unique, a host class is required unless the source is synthetic, and `recording.to` is not before `recording.from`.
- For trajectories: the trajectories of the generators and of the splits each add up to `trajectories`, the trajectories of the repositories do not exceed it, incident sources equal the card source unless it is `mixed`, at least one repository or incident exists, and `gates.contamination_references` describes the lists that were checked exactly when the contamination gate is on.
- Splits do not overlap and name only declared members: runs for traces, repositories and incidents for trajectories.
- `known_gaps` is not empty. An honest card always has gaps.
- A trajectory card with a training purpose (`sft` or `preference`) must have applied the terms, license, poisoning and privacy gates, must say that a person reviewed the redaction, must not list a generator whose terms forbid training (`hosted-forbids-training` or `unknown`), and must list only permissive repository licenses.
- The privacy scan reads every text and fails the card on an e-mail address, an absolute home path (`/home/...`, `/Users/...`), an IPv4 address outside `192.0.2.0/24`, `198.51.100.0/24`, `203.0.113.0/24`, `127.0.0.1` and `0.0.0.0`, a credential-shaped token and a private key block.

## Commands

```console
$ sysora-ml card validate CARD [--data DIR]
$ sysora-ml card render CARD
```

`validate` exits 0 when the card is valid, 1 when there are problems, one per line, and 2 when the file cannot be read. `render` prints the card as Markdown and exits 1 when the card is not valid.

With `--data DIR` the validator also checks the card against the files. For traces, every run of the card must have a trace in the directory, the directory must hold no run the card omits, the recording interval and the tool version in each trace header must match the card, each run must start inside the recording period, and the fault timelines must agree with the faults and domains of the card. For trajectories, the trajectory files in the directory are read and their totals and their counts per split, per generator and per repository, their redaction replacements, the license given to each repository and the source given to each incident are compared with the card. A trajectory whose repository and incident fall in different splits is reported. The check also runs when the card has meaning problems, and it does not run when the card cannot be parsed.

## What is verified and what is not

Verified by tests: the parser, every rule above, the privacy scan, the `--data` cross-checks on synthetic data built in temporary directories, the renderer and the exit codes.

Not verified: any card of a real dataset. **Verify** that the privacy scan is a safety net and not a proof, because it finds patterns and not meaning, so a person still reads the data before it is published.
