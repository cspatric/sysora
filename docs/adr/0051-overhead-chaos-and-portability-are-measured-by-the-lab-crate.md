# 0051. Overhead, chaos and portability are measured by the Lab crate and judged on intervals

- **Status:** Accepted
- **Date:** 2026-12-19
- **Deciders:** Project owner

## Context

Experiments E1, E11 and E12 ask for an overhead measurement with and without the agent, chaos cases and a system call audit, and golden snapshots of procfs, sysfs and cgroup trees. The repository had `scripts/footprint.sh`, a single measurement of the agent alone, and no check that a change did not raise the cost.

## Decision

We will measure in `sysora-lab`. The overhead runner makes pairs of runs, with the agent and without it, in an order that alternates with the seed, for three scenarios: idle, a web-like load, and the web load with a held block of memory. It records the host load before and after each run, marks a run unreliable when the load per core is above 0.5 and drops its whole pair from the summary, and writes bootstrap intervals to a JSON file. `compare-cost` fails only when a cost rises by more than the threshold and the intervals are separated, and a value that was not measured is reported as not comparable. The chaos cases are integration tests on fake host trees, and the audit runs a whole agent under `strace` and lists any program executed and any write outside the run directory. A snapshot is a scrubbed copy of the files that the collectors read, with committed expectations; the capture refuses to write a tree that still holds the host name, the machine id, the user name, the home directory, a public address or a hardware address, and the test scans every committed snapshot for them again.

## Alternatives considered

- **Extend `footprint.sh`.** A shell script cannot hold the paired design, the intervals or the tests of its own logic.
- **Capture whole `/proc`.** It holds process names and command lines of the host. A whitelist of the files the collectors read is smaller and can be checked.

## Consequences

- **Positive:** a cost change is checked with a stated rule, and the logic of the measurement has unit tests.
- **Negative:** one laptop is not R2 or R4. The first overhead numbers are laptop numbers, and the acceptance of E1 is not decided by them. The snapshot set holds one host, so the six-distribution acceptance of E12 is not met.
- **Follow-ups:** run the same commands on R2 and R4, capture snapshots from other kernels, a cgroup v1 host and a musl host, and add a chaos case for a hung mount when a FUSE server exists.
