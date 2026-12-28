# sysora-protocol

The wire protocol between Sysora agents and the Hub: frame header, message types, a bounded
codec and version negotiation. It is types and codec only. It opens no sockets, starts no
threads, needs no async runtime and depends on `thiserror` alone, so the host agent can link it
without pulling any transport.

The decision record is [ADR 0040](../../docs/adr/0040-hub-wire-protocol.md).

## Frame

Every message travels in one frame over a TLS 1.3 stream:

```text
+--------+--------+----------------------+----------------------+
| type   | flags  | length               | payload              |
| 1 byte | 1 byte | 4 bytes, big endian  | `length` bytes       |
+--------+--------+----------------------+----------------------+
```

`flags` is reserved and must be zero in version 1; a receiver rejects a frame with a non-zero
flag. A receiver validates the header before it reads or allocates the payload: unknown type,
reserved flags and a length above the cap for that type are all refused from the six header
bytes alone.

| Code | Type | Direction | Payload cap |
| ---: | --- | --- | --- |
| 1 | `hello` | agent to Hub | 16 KiB |
| 2 | `welcome` | Hub to agent | 16 KiB |
| 3 | `error` | both | 16 KiB |
| 4 | `batch` | agent to Hub | negotiated `max_frame_bytes` (default 1 MiB) |
| 5 | `ack` | Hub to agent | 64 KiB |
| 6 | `ping` | agent to Hub | 64 bytes |
| 7 | `pong` | Hub to agent | 64 bytes |
| 8 | `goodbye` | both | 1 KiB |
| 9 | `renew request` | agent to Hub | 16 KiB |
| 10 | `renew response` | Hub to agent | 16 KiB |
| 16 | `enroll request` | agent to Hub | 16 KiB |
| 17 | `enroll response` | Hub to agent | 16 KiB |

The payload is Protobuf wire format (varints and length-delimited fields, proto3 semantics:
default values are not written). The normative schema is
[`proto/sysora_hub_v1.proto`](proto/sysora_hub_v1.proto). The codec is hand written so that every
limit is checked before the allocation it would cause; no Protobuf runtime and no code generator
is part of the build. Enumerations travel as `uint32` and unknown values are kept, never an
error.

## Messages

| Message | Carries |
| --- | --- |
| `Hello` | supported version range, agent version, boot id, send time, resource labels (at most 32), capabilities (at most 32), spool counters |
| `Welcome` | selected version, Hub version, session id, Hub time, the negotiated `Limits`, in-flight window, keep-alive interval, whether the credential should be renewed |
| `ErrorFrame` | error code, short message, retry delay, supported version range, fatal flag |
| `Batch` | batch id, records, spool counters |
| `Record` | kind (finding, incident, status, case file), schema, boot id, sequence, time, content type, opaque payload, optional id |
| `Ack` | batch id, outcome (accepted, deferred, rejected), accepted and duplicate counts, per-record rejections by batch index, retry delay, window |
| `RenewRequest`, `RenewResponse` | a new public key with a proof of possession, the new certificate and its validity |
| `EnrollRequest`, `EnrollResponse` | one-time token, public key and proof, the issued certificate, the Hub CA certificate, host id, tenant and validity |

Record payloads are opaque to the protocol. A finding or incident payload is the JSON the agent
publishes to its other sinks (content type `application/json`, schema as in
[observers](../../docs/observers.md)), a status payload is a JSON status snapshot and a case
file is bytes the producer owns. The Hub interprets what it needs to index and stores the rest
as received.

Findings and incidents carry the agent's own `(boot id, sequence)` and are deduplicated on that
key. Status snapshots and case files carry sequence `0`: they are idempotent, latest wins, and
are keyed by record id.

## Limits

`Limits` is the set the Hub announces in `Welcome` and both sides enforce afterwards.

| Limit | Default | Ceiling |
| --- | ---: | ---: |
| `max_frame_bytes` | 1 MiB | 16 MiB |
| `max_batch_records` | 256 | 4096 |
| `max_record_bytes` (finding, incident, status) | 64 KiB | frame minus 1 KiB |
| `max_case_file_bytes` | 512 KiB | frame minus 1 KiB |

`Limits::validate` refuses zero values, values above the ceiling and a frame too small to carry
one maximum-size record. An agent also clamps what the Hub announces to its own ceiling.

## Decoder guarantees

- Every length-delimited field is checked against the bytes that remain before anything is
  allocated, so a hostile length costs nothing.
- Every string and byte field has its own maximum; repeated fields have maximum counts.
- Decoding charges a budget for each allocation (field bytes plus the size of each element
  struct). The budget is the input length plus `max_batch_records` record structs plus 4 KiB, so
  decoder memory is bounded by the frame cap and the record cap, not by what the input claims.
- Messages are not recursive, so nesting depth is fixed by the schema.
- Unknown fields are skipped, a known field with the wrong wire type is an error, invalid UTF-8
  is an error and integers that do not fit their type are an error.
- Nothing in the crate panics on input; the test suite feeds it random and mutated bytes.

## Compatibility

- The protocol version is negotiated in the handshake: the agent sends the range it speaks, the
  Hub answers with the highest version in both ranges or an `ErrorFrame` with
  `version_unsupported` and the range it supports. Version 1 is the only version.
- Within a version only additive changes are allowed: new optional fields, new enumeration
  values and new record kinds, all of which older receivers ignore or reject per record. A new
  frame type, a changed field meaning or a changed limit semantics needs a new version.
- The Hub supports the current version and the previous one. The frame header and the `Hello`
  layout are frozen so that any future Hub can read the first message of any past agent.
- The `.proto` file, the golden frames in `tests/golden` and an interoperability test against an
  independent Protobuf implementation keep the three views of the format identical.

## Tests

- Golden frames: one committed hex frame per message, encoded and decoded. Regenerate with
  `SYSORA_UPDATE_GOLDEN=1` and review the diff: a changed golden file is a wire change.
- Interoperability: the codec is checked in both directions against `prost`, a separate
  Protobuf implementation used only in tests.
- Robustness: random bytes, bit flips, truncations, duplicated and spliced segments of valid
  frames, hostile varints and lengths, all frame headers; no panics, decoded size within the
  budget, and anything that decodes re-encodes to an equal message.
