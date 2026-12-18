# 0040. Hub wire protocol: framed Protobuf messages over mutually authenticated TLS 1.3

- **Status:** Accepted
- **Date:** 2026-12-18
- **Deciders:** Project owner

## Context

Milestone M10 adds a Hub that receives findings, incidents, status snapshots and case files from many hosts. The [ADR index](README.md#planned) listed this decision as "gRPC and Protobuf with mutual TLS" and [ADR 0013](0013-host-and-intelligence-planes.md) asked for a narrow typed protocol that keeps the host plane free of a large dependency tree.

What the protocol has to satisfy:

- The channel is outbound from the agent. The agent never opens a listening port, and nothing in the protocol lets the Hub tell the agent to do something.
- Delivery is at-least-once. The agent keeps what it has not seen acknowledged and the Hub deduplicates.
- Every size is bounded before it costs memory: the Hub reads input from hosts it does not fully trust, and the agent runs on machines with 2 to 4 GB.
- The host build keeps its size and dependency budget ([budgets](../budgets.md), [modules](../modules.md) rules R1 and R9). A host without a Hub setting must not link a transport stack at all.
- Mutual TLS 1.3 with no plaintext fallback, one identity per host ([security](../security.md) SR-38 to SR-42).

The host agent is synchronous and has no async runtime ([ADR 0013](0013-host-and-intelligence-planes.md)). gRPC needs an HTTP/2 stack and an async runtime in the client, so the choice is not free. Two probe programs were built outside the repository on 2026-12-18 to put numbers on it. Each is the smallest client that connects with mutual TLS 1.3 and exchanges one request and one response, built with the workspace release profile (thin LTO, one codegen unit, stripped), on the development machine, one run each:

| Probe | Stripped binary | Over an empty program | Dependency packages | Resident memory, connected and idle | Threads |
| --- | ---: | ---: | ---: | ---: | ---: |
| Empty program (baseline) | 320,016 B | none | n/a | n/a | 1 |
| Framed messages over rustls with the `ring` provider | 1,651,776 B | about 1.33 MB | 21 | 3.2 MiB | 1 |
| gRPC with tonic 0.14 on a current-thread tokio runtime | 3,202,456 B | about 2.88 MB | 76 | 4.7 MiB | 1 |

The package count of the framed probe includes the certificate generator that created the test certificates, so it overstates the client alone. These are probe numbers, not the final agent: the real uplink adds its own code on top of either stack, and a different machine or toolchain moves the figures. What they show is the relative cost: the gRPC client costs about twice the binary size and more than three times the dependency packages, and it brings a runtime and a thread model the host agent does not have.

## Decision

We will use a small framed protocol over TLS 1.3 instead of gRPC.

1. **Transport.** One TCP connection per agent, TLS 1.3 only, rustls with the `ring` provider, no OpenSSL. The session uses mutual authentication and the ALPN protocol `sysora-hub/1`. Enrollment, where the agent does not yet have a certificate, uses the separate ALPN protocol `sysora-enroll/1` on the same port with server authentication only. There is no plaintext mode and no fallback. The credential model is decided in ADR 0041.
2. **Frame.** Six bytes (type, flags, big-endian length) followed by the payload. Flags are reserved and must be zero. The receiver judges a header from its six bytes alone: unknown type, reserved flags or a length above the cap for that type are refused before any payload is read.
3. **Payload.** Protobuf wire format with proto3 semantics, from a hand-written codec in the `sysora-protocol` crate. The normative schema is the `.proto` file in the crate. The codec has no runtime and no code generator; it checks every length against the remaining input before allocating, gives every field a maximum, caps repeated fields, and charges every allocation to a budget derived from the input length and the record cap. Unknown fields are skipped and unknown enumeration values are kept.
4. **Messages.** `Hello` and `Welcome` open a session and carry the version range, the capabilities and the limits the Hub enforces. `Batch` carries records, `Ack` answers per batch, `Ping` and `Pong` keep an idle link alive, `Error` and `Goodbye` end or refuse, and `RenewRequest`, `RenewResponse`, `EnrollRequest` and `EnrollResponse` handle credentials. A record is a kind (finding, incident, status snapshot, case file), a schema number, the agent's boot id and sequence, a time, a content type and an opaque payload. The protocol does not interpret payloads.
5. **Delivery.** At-least-once. The agent sends at most the announced window of batches without an answer and keeps every record in its spool until the batch is acknowledged as accepted. A deferred batch is retried after the delay in the `Ack`; a rejected batch is dropped and counted. The Hub deduplicates findings and incident events on `(host, boot id, sequence)`. Status snapshots and case files are idempotent, carry sequence zero and are keyed by record id with the latest time winning. An acknowledgement means the Hub stored the batch, not that it read it.
6. **Versions.** The agent sends the range it speaks and the Hub answers with the highest common version or a fatal `Error` that names the range it supports. Within a version only additive changes are allowed: new optional fields, new enumeration values and new record kinds. A new frame type or a changed meaning needs a new version. The Hub supports the current and the previous version, and the frame header and the `Hello` layout never change.
7. **Direction.** The only frames the Hub sends are `Welcome`, `Ack`, `Pong`, `Error`, `Goodbye` and the two credential responses. No frame carries a command, a probe request or a configuration change. Anything of that kind is a new protocol version with its own decision.

## Alternatives considered

- **gRPC with tonic and prost.** The index's earlier plan. Rejected for the host side by the measurement above: twice the binary growth, three times the packages, and an async runtime and HTTP/2 in a process that has neither. It would also leave the decode bounds to generated code, which bounds the message size but, to our knowledge, not element counts or per-field lengths (**Verify** against the exact prost version before anyone reconsiders). What we give up: off-the-shelf tooling such as `grpcurl`, HTTP/2-aware load balancers and generated clients in other languages. The `.proto` file and a protocol this small keep a second implementation cheap.
- **JSON lines over TLS.** Rejected. It is easy to read but has no schema, no field-level bounds that a parser enforces for free, and it inflates binary payloads such as case files. The records inside the batches are JSON already because that is what the other sinks publish.
- **A custom binary format without Protobuf.** Rejected. Protobuf wire format gives forward and backward compatibility rules that are well understood, a schema other languages can compile, and an independent implementation to test ours against.
- **Protobuf through prost without gRPC.** Rejected for the host build: the generated code and its dependencies are larger than the hand-written codec, and the limits we need would still have to be added around it. prost stays as a dev dependency that checks our bytes against an independent implementation.
- **QUIC or HTTP/3.** Rejected for now. It adds a transport stack and a UDP path that many networks block, and the load is a few kilobytes per second.
- **Compression in the protocol.** Not in version 1. The records are small, the target is 5 KiB per second on average ([budgets](../budgets.md)), and compression adds a decoder whose output size must also be bounded. It can arrive as a capability without a version change.

## Consequences

- **Positive:** the host build gains only rustls and the codec behind a feature, and a host without a Hub setting links neither. Every size on the wire has a stated bound that a test checks. The `.proto` file, the golden frames and the test against an independent Protobuf implementation keep three views of the format identical.
- **Negative:** we own the framing and the flow control that HTTP/2 would give for free, and a second-language client needs the frame description as well as the `.proto`. The hand-written codec is code that has to stay correct; the golden frames and the random and mutated input tests are how that is kept.
- **Risks:** a change to a golden file is a wire change and needs review as one. The window and the batch limits are untuned: the defaults are 4 batches in flight, 256 records and 1 MiB per frame, chosen from the budgets and not from a load test.
- **Follow-ups:** measure the Hub under a load of many simulated hosts and tune the window and the batch size from that. Decide whether compression is worth a capability once real payload sizes are known. Record the measured binary growth of the final uplink feature in the [distribution](../distribution.md) notes.
