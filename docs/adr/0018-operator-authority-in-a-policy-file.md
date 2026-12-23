# 0018. The operator's authority is written in a policy file that the agent cannot write

- **Status:** Accepted
- **Date:** 2026-12-14
- **Deciders:** Project owner

## Context

Operators ask where to allow `sudo` and automatic changes. Today there is no such place, on purpose: `sysora.toml` refuses `[remediation]`, `agent.mode` and every other key that would grant authority, because nothing in the agent acts on them ([Configuration](../configuration.md#what-the-file-does-not-control)). [ADR 0014](0014-reasoning-separate-from-execution.md) says that authority must belong to code that reads no model text, and it leaves the policy language to a later ADR. It does not say where the operator writes the policy or how that file is protected.

The question matters because `sysora.toml` is the wrong place. The agent reads it, and the agent parses kernel files, container names and, later, model output. Configuration management often writes it, an orchestrator mounts it from a ConfigMap, and `sysora config show` prints it. A switch for authority in a file with that exposure can be reached by the thing that is being steered, or flipped by a wide set of people.

## Decision

We will keep authority in a separate file, `policy.toml`, that only the policy engine and the executor read, and that the observing agent can neither take as a setting nor write.

1. **A separate file with its own location.** The default path is `/etc/sysora/policy.toml`. The path is a setting of the executor and of the policy engine, never of `sysora.toml`, of an environment variable or of a process that faces a model. `sysora.toml` keeps refusing authority keys.
2. **Absent means nothing is allowed.** With no file, an empty file or a file that fails validation, the policy engine denies every request and the agent stays at L0 and L1. A reload that fails keeps the last valid policy and says so. A start with no valid policy denies everything.
3. **The file is protected as `sudo` protects its configuration.** The reader refuses a policy file, or a directory above it, that root does not own or that a group or another user can write. It refuses a symbolic link in the path. The user that runs the observing agent cannot write the file.
4. **Typed, closed and strict.** The file is TOML with unknown keys refused, as in [ADR 0009](0009-toml-configuration.md). It names actions only by identifier from the executor's catalog, which starts empty ([ADR 0014](0014-reasoning-separate-from-execution.md), point 5). Every entry has the typed parameters that the catalog defines. No entry holds a command line, a shell string or a pattern that a model could fill in.
5. **Grants are narrow and they expire.** An entry names one action, the scope it applies to, the highest autonomy level it may reach, whether approval is needed, the change windows, a rate limit and an expiry date. A policy without an expiry is refused, so that a grant forgotten on a host ends by itself. A `deny` entry beats any `allow`.
6. **There is no `sudo` switch.** What the executor can do is set by the operating system and not by Sysora: the capabilities of its unit, a polkit rule limited to named units, or a `sudoers` entry for one exact argument vector. The policy decides whether and when the executor may use what it was given, and the operating system decides what it can give. Both have to allow an action, and Sysora never asks for general root.
7. **Approval is the default.** An entry that allows an action without approval is valid only at L4, only for a reversible action of the catalog and only inside a change window. Everything else at L3 needs a bound approval, as in ADR 0014.
8. **The operator can test a policy before it applies.** `sysora policy check FILE` validates it and says in plain words what it allows. `sysora policy simulate FILE --trace TRACE` replays recorded requests and says what would have been allowed, denied or sent for approval ([ADR 0016](0016-traces-as-the-input-of-the-analysis.md)). Neither command acts.
9. **Every decision is audited**, with the hash of the policy file that made it.

## Alternatives considered

- **A `[remediation]` table in `sysora.toml`, as the [illustrative configuration](../security.md#illustrative-default-configuration) sketches.** Not chosen. It puts authority in the file with the widest audience and the most writers, and in a file that the observing agent loads.
- **Environment variables or command-line flags.** Not chosen. Every user can see a command line in the process listing, every child process inherits the environment, and an orchestrator manifest often sets both for many hosts at once.
- **A policy in the Hub only.** Not chosen as the only place. A Hub that is compromised or unreachable would then decide for every host, and a host with no Hub could not be limited at all. Where the policy engine is enforced is still open in ADR 0014. This ADR says only how a host-side policy is written and protected.
- **A general policy language from the start, such as Cedar or Rego.** Deferred. This ADR fixes the location, the protection and the shape of the entries. A language can replace the body of the file later without changing the rules above.
- **`sudo` rules written by Sysora.** Rejected. A tool that edits the rules of `sudo` holds the authority that the rules were meant to limit.

## Consequences

- **Positive:** the file that grants authority is small, read by few programs, writable by root only and refused when its permissions are wrong. An operator sees all the authority of a host in one place and removes it by deleting the file.
- **Negative:** one more file to deploy, with a second owner. A container or a Kubernetes pod needs it mounted read-only from a source that root owns, which a ConfigMap does not give by itself. An operator who wants one switch for everything does not get it.
- **Risks:** a wrong entry is a vulnerability, which is why a policy can be simulated first. Expiry dates add operating work and can leave a host without a grant at a bad moment, and the failure is always to deny.
- **Follow-ups:** the ADR for where the policy engine runs, named in ADR 0014. The permission rules for a container, where the owner of a file is not always root.

## Implementation (2026-12-18)

Built at the request of the project owner as the crate `sysora-policy`, with the language in [ADR 0035](0035-policy-language-tool-schemas-and-provenance.md). The commands `sysora policy check`, `simulate` and `show` exist behind the cargo feature `harness`.

- The reader opens the file with `O_NOFOLLOW`, checks the owner and the mode on the open file and on every directory above it, and bounds the size at 256 KiB. A user level installation passes `--allow-user-owned`.
- **A missing file denies everything on a reload**: deleting the file removes the authority. **A file that is invalid or fails the permission checks keeps the previous policy** and says so. A first load that fails denies everything.
- Allow rules need an expiry, and a rule with approval `never` needs one exact tool, a change window and roles that are all autonomous.
- **Kubernetes:** a ConfigMap mounted as files uses symbolic links, which the reader refuses. Mount the policy from a source that root owns without links, or copy it at start.
- The owner check for `root` is tested only as "refused when the user is not root": the tests run unprivileged and cannot create a file that root owns.
- Authority keys are still refused in `sysora.toml`. There is no `[harness]` section.
