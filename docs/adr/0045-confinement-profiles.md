# 0045. Opt-in confinement profiles, applied from outside

- **Status:** Accepted for the profile files. In-process confinement is not built.
- **Date:** 2026-12-18
- **Deciders:** Sysora maintainers

## Context

The agent reads kernel files, writes a status file and a records file, and opens no port. A flaw in it, or in a library it links, would run with the privileges of its user. Operators of hardened hosts ask for a seccomp filter, an AppArmor profile and a systemd unit that say what the agent needs, so that they can state it in their own review. The agent could also confine itself: set `no_new_privs`, drop capabilities and install a filter early in `main`.

## Decision

We will ship the profiles as files and apply them from outside the process.

- `deploy/systemd/sysora.service` keeps its settings, `deploy/seccomp/sysora.json` is an allowlist for container runtimes and `deploy/apparmor/usr.bin.sysora` is a profile for hosts with AppArmor.
- The seccomp list comes from observation, not from a guess: `strace -f` of the running agent, plus the calls that the Rust standard library and the signal handler need, and a test pins both the observed calls and a list of calls that must never be allowed.
- Each profile is opt-in. Nothing in the agent depends on one being present, and nothing in the agent checks that one is.
- We will not build confinement inside the process. The agent is written without `unsafe`, and the two ways to do this in Rust, a crate such as `seccompiler` or calls through `rustix`, add code that has to be audited against kernels and architectures that we cannot test here. A filter that is wrong kills the agent on a host that was working.
- The schema of the configuration file was decided in the same change as a later note of [ADR 0009](0009-toml-configuration.md).

## Alternatives considered

- **Self confinement with `seccompiler`.** It protects installs that never apply a profile. It was not chosen because the list of calls differs by libc, architecture and kernel, a mistake is a crash that the operator cannot fix without a new build, and the profile file gives the same protection to the operators who ask for it.
- **Drop capabilities and set `no_new_privs` at start.** The agent already runs without capabilities in every documented deployment, so this adds code and no protection there. It would matter to someone who starts it as root, which the documents tell them not to do.
- **A profile generated at build time.** It would need the tracing to be repeated for every release on every architecture. The test of the observed calls is the part that can be repeated.
- **An SELinux policy.** It needs a policy toolchain and a host with SELinux to test, and none is available. It is not built.

## Consequences

- **Positive:** an operator can read and review exactly what the agent needs, and the checks that run without privileges, the JSON test, the AppArmor parser, the systemd analysis and a run under an equivalent filter, run in the gate.
- **Negative:** the profiles were derived from one run on one machine, and a code path that did not run, such as `collectors.cgroup.names` talking to a container runtime, or the `musl` build, may need a call that is missing. The AppArmor profile was never loaded into a kernel. A profile can drift from the code that it describes, and the test catches only the removal of an observed call.
- **Follow-ups:** trace the agent with every collector and the container name lookup on both architectures and under `musl`, load the profiles under Docker, Kubernetes and an AppArmor kernel, and write the SELinux policy. **Verify** all three.
