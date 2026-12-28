# 0067. A small read-only D-Bus client lives in the repository

- **Status:** Accepted
- **Date:** 2026-12-22
- **Deciders:** Project maintainers

## Context

[ADR 0066](0066-journald-and-d-bus-are-approved-sources-with-bounded-exceptions.md) approves a read-only systemd client. It needs the `ListUnits` call of the manager and three properties of a unit. That is the connection to a Unix socket, the `EXTERNAL` authentication, a `Hello`, and the marshalling of a handful of types: strings, object paths, integers, variants, arrays and structures.

[ADR 0026](0026-context-sources-beyond-the-kernel.md) rejected `zbus` as a large dependency tree with an async runtime. This time the trees were measured, in a scratch project outside the repository, with `cargo tree -e normal` on 2026-12-22:

| Crate | Distinct crates in its normal tree | What it brings |
| --- | --- | --- |
| `zbus` 5.19.0, default features | 65 | An async stack (`async-io`, `async-executor`, `async-process`, `polling`, `blocking`), `serde`, `tracing`, `uuid` and procedural macros. |
| `rustbus` 0.19.3 | 15 | `nix` 0.26.4, `libc`, `bitflags` 1.3.2, `thiserror` 1.0.69, `syn` 1 and 2. |
| `sysora-dbus` | 2 | `rustix` and `thiserror`, which the workspace already uses. |

The source of neither crate was audited here, and their licenses were not checked.

## Decision

We will write the subset of the D-Bus protocol that the calls need, in a new crate `sysora-dbus`, and we will not add `zbus` or `rustbus`. The reasons are the measured tree, the absence of an async runtime in a host agent, and that the decoder reads **untrusted replies**, which we want to own, bound and test with hostile input.

- **Read-only by construction.** The calls are built only by constructors for `Manager.ListUnits`, `Properties.Get` and `GetAll`, `DBus.NameHasOwner` and `GetNameOwner`, and `Peer.Ping`, plus the `Hello` that every connection sends. The connection checks the list again before it writes, so a call built any other way, such as `StartUnit`, is refused with an error and nothing reaches the socket. A test sends names outside the list and asserts that the fake bus saw none of them.
- **Bounded input.** A message is limited to 8 MiB by default, and the limit is applied from the 16 byte fixed header, before the body is read. Header fields are limited to 16 KiB, arrays to 64 MiB and to the message, a signature to 255 bytes, array and structure nesting to 32 and variant nesting to 8, and the decoded values to 65,536. Strings must be valid UTF-8 without a NUL, object paths and signatures are validated, padding must be zero, a duplicated header field is refused, and a message that carries file descriptors is refused. A batch of calls is limited to 64 calls and 256 KiB.
- **A deadline on every read and write.** The deadline is absolute, so a reply that never ends, or one that arrives a byte at a time, cannot extend it. The connection itself is made without blocking, with the same deadline.
- **Tested against hostile input.** The tests have byte-exact vectors for `Hello`, every prefix and every single-byte change of valid replies, huge arrays, deep nesting, wrong types, truncated frames, an authentication line that never ends and a server that closes right after the handshake, through a fake bus in the same crate (feature `fake`), which the collector tests use as well.
- **Behind a feature.** `sysora-collectors` has the `dbus` feature, off by default, and `sysora-cli` forwards it. A build without it still accepts `systemd-units` in the configuration and reports the collector `unsupported`, with a reason that says the build lacks the feature. The release workflow was not changed, so published builds do not have it until it is.

## Alternatives considered

- **`zbus`.** 65 crates and an async runtime in a host agent, for two calls.
- **`rustbus`.** Small and synchronous, but a general client: it can send any method, so the read-only guarantee would still be ours to enforce, and the decoder of untrusted replies would be someone else's, on `nix` 0.26 and `bitflags` 1. Its code was not audited here.
- **The `dbus` crate.** A binding to `libdbus`, which needs the C library and `unsafe` calls.
- **Calling `busctl` or `systemctl`.** Process execution for something that a socket does without it.

## Consequences

- **Positive:** two dependencies that already exist, no `unsafe`, no runtime, and a decoder that is bounded and tested with hostile replies. On the development host the system bus listed 1,008 units unprivileged in 13.5 ms and read the properties of 48 services in 20.1 ms in total, in a test build.
- **Negative:** the project owns a protocol parser, limited to the types the calls need: a reply with another shape is an error, and not a value. It was verified against `dbus-daemon` only. `dbus-broker`, which some distributions use, was not available: **Verify**. A manager older than systemd 235 has no `NRestarts`, and the restart series are then absent.
- **Follow-ups:** run the client against `dbus-broker`; decide whether the release workflow enables the feature; add signals (events) only if a decision needs them, with their own bounds, because a subscription changes the cost model of the connection.
