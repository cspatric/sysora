# 0068. Netlink socket queries and route groups use `rustix`, without a netlink crate

- **Status:** Accepted
- **Date:** 2026-12-23
- **Deciders:** Project maintainers

## Context

The `sockets` collector reads `/proc/net/tcp`, which the kernel documents as deprecated in favor of `NETLINK_SOCK_DIAG`. The event-driven sources of `sysora_collectors::watch` could also be woken by the `RTMGRP_LINK`, `RTMGRP_IPV4_ROUTE` and `RTMGRP_IPV6_ROUTE` multicast groups of `NETLINK_ROUTE`. The workspace forbids `unsafe`, and `rustix` is already a dependency with the `event` feature.

What `rustix` 1.1 offers, read from its source: `socket_with` with `AddressFamily::NETLINK`, the `netlink::SOCK_DIAG` protocol, `SocketAddrNetlink::new(pid, groups)`, `bind`, `sendto` and `recv` with `RecvFlags::TRUNC`. The `net` feature adds no crate to `Cargo.lock`.

## Decision

We will build both on `rustix` with its `net` feature, and we will not add a netlink crate.

- **The query is one fixed 72 byte message** (`inet_diag_req_v2` for TCP, every state, no extensions), built in one function and tested byte by byte. The reply parser reads `nlmsghdr` and the first 72 bytes of `inet_diag_msg` with checked offsets and keeps only counters. A netlink crate would bring a general message model and attribute parsers that the collector does not use, and its decoder of untrusted bytes would not be ours to bound.
- **Bounded by construction.** One absolute deadline for each round, a 64 KiB receive buffer, a datagram that does not fit refused instead of cut, a limit on the records examined, and nothing kept per socket.
- **A refusal is a state, not a zero.** `EPERM` and `EACCES`, and a socket the sandbox does not allow, are `denied`; a family or protocol the kernel does not have is `unsupported`.
- **The route groups only wake.** `NetlinkSource` drains the socket and reports that something happened. It does not parse a route or a link, so the collector that wakes still reads the truth from its usual files, and the polled schedule is the reconciliation. The sources are returned by `netlink_sources()` and are not in `standard_sources`, and the agent does not start them yet.

## Alternatives considered

- **`neli`, `netlink-packet-sock-diag` or `rtnetlink`.** Their dependency trees were **not measured** here. The measured size of the code needed is a few hundred lines, so the saving would be small and the parsing of untrusted bytes would move into a dependency.
- **Keep `/proc/net/tcp` only.** It stays, as the `sockets` collector. On a table of about 700 sockets the procfs read was faster than the netlink dump in a debug build (4 ms against 13 ms), so netlink is **not** presented as a speed gain at that size. The reasons for it are the kernel's recommendation and the bounded, binary interface for very large tables, which was **not measured**.
- **A process that runs `ss`.** Process execution for something a socket does without it.

## Consequences

- **Positive:** no new crate, no `unsafe`, no privilege for TCP counts or for receiving link and route notifications (both measured as an unprivileged user), and a parser that is tested on bytes captured from the kernel and on hostile input.
- **Negative:** the shipped systemd unit has `RestrictAddressFamilies=AF_UNIX`, so the collector is `denied` there until a drop-in adds `AF_NETLINK`; that was **not verified** under the unit. Two collectors now count TCP sockets under different names.
- **Not decided here:** the process connector (`NETLINK_CONNECTOR`) is a different interface that needs `CAP_NET_ADMIN`, and it is not part of this decision.
