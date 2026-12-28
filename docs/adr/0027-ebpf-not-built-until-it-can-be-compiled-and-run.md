# 0027. eBPF is not built until it can be compiled and run

- **Status:** Accepted
- **Date:** 2026-12-18
- **Deciders:** Project maintainers

## Context

eBPF would give per-event data that counters do not: scheduling latency per task, block I/O latency per request, TCP retransmits per connection. The options are Aya (Rust, pure Rust loader, programs built with `bpf-linker`) and `libbpf-rs` (a C library through bindings, needs `libbpf`, `clang` and a skeleton generator).

What this environment can do, measured on the development host (Linux 7.0, uid 1000, no root, no sudo):

| Need | Result |
| --- | --- |
| `bpf-linker` | Not installed. |
| `clang`, `llvm-config` | Not installed. |
| `bpftool` | Present, `/usr/sbin/bpftool`, not usable without privilege. |
| Kernel BTF | `/sys/kernel/btf/vmlinux` is present, 7 MiB. |
| `kernel.unprivileged_bpf_disabled` | `2`: loading programs needs `CAP_BPF` or `CAP_SYS_ADMIN`, and the setting cannot be switched on without root. |
| Root or a capability | None. |

So no eBPF program could be loaded here, and the toolchain to compile one is missing. A program that is written and never run would be untested code in a privileged path, and a claim that it works would be a fabrication.

## Decision

We will not add eBPF code, a dependency on Aya or `libbpf-rs`, or an `ebpf` feature now. The documentation keeps eBPF as planned, with this ADR as the exact blocker: no way to compile and load a program in the build and test environment.

The use cases are covered at lower resolution by signals that exist: pressure stall information and its triggers for CPU, memory and I/O contention, per-device I/O latency and discard and flush rates from `/proc/diskstats`, TCP retransmits, timeouts and listen drops from `/proc/net`, OOM victims and block or filesystem errors from the kernel log, and cgroup event files. What they cannot give is per-task attribution of latency and per-connection detail.

## Alternatives considered

- **Aya.** Pure Rust and the better fit with the workspace rules, but it needs `bpf-linker` (and a nightly toolchain for the program side) and a privileged host to run.
- **`libbpf-rs`.** Needs `clang`, `libbpf` and C bindings, which conflicts with the small, auditable build.
- **Writing a program without running it.** Rejected: untested privileged code.

## Consequences

- **Positive:** nothing unverified ships; the reasons are on record and measured.
- **Negative:** no per-task or per-connection latency attribution.
- **Follow-ups:** revisit when a build environment has `bpf-linker` and a host where a capability can be granted for tests; the first program would be read-only, behind a feature (R9), and off by default.

## Follow-up note, 2026-12-22

The environment was measured again, on the same development host, with the commands that follow, and nothing changed: eBPF stays unbuilt and no code or dependency for it was added.

| Need | Result on 2026-12-22 |
| --- | --- |
| Kernel | `7.0.0-44-generic`, uid 1000. |
| `kernel.unprivileged_bpf_disabled` | `2`, as before. |
| `bpf-linker`, `clang`, `llvm-config` | None is installed (`command -v` finds none of them). `gcc` exists, and it does not target BPF. |
| `bpftool` | `/usr/sbin/bpftool` v7.7.0 with libbpf 1.7. `bpftool prog show` fails with `Operation not permitted`. |
| Kernel BTF | `/sys/kernel/btf/vmlinux` is present, 7,134,362 bytes. |
| Capabilities | `CapEff`, `CapPrm`, `CapInh` and `CapAmb` of the shell are all zero, so there is no `CAP_BPF` and no `CAP_SYS_ADMIN`. |

The blocker is the same: a program could be neither compiled nor loaded here.
