# sysora-dbus

A minimal, read-only D-Bus client for Sysora. It exists for one job: asking `systemd` over the system bus which units are failed or restarting, without `systemctl`, without a shell and without a large dependency tree.

It has no async runtime and depends on `rustix` (a Unix socket and the user id) and `thiserror`. There is no `unsafe`.

## What it does

- Connects to a Unix socket with a deadline, authenticates with `EXTERNAL` and the effective user id, and sends `Hello`. The connection is made for one round of a collector and dropped after it.
- Encodes the method calls it sends and decodes the replies it reads: the basic types, arrays, structs, dictionary entries and variants, with the alignment rules of the specification, little endian when sending and either byte order when receiving.
- Applies a deadline to every connect, write and read. The deadline is an absolute instant, so a reply that arrives one byte at a time cannot extend it.
- Calls `org.freedesktop.systemd1.Manager.ListUnits` and reads `NRestarts` and `Result` of a service and `ActiveEnterTimestamp` of a unit.

## What it refuses

- **A method that is not on the read-only list.** `read_only_methods()` lists them: `ListUnits`, `Properties.Get` and `GetAll`, `NameHasOwner`, `GetNameOwner` and `Ping`. `Call::new` and `Connection::call` refuse anything else before a byte is written, so `StartUnit`, `StopUnit`, `RestartUnit`, `KillUnit`, `Reload`, `Properties.Set`, `Subscribe`, `AddMatch` and every other state-changing method cannot be sent. `Hello` is sent by the connection itself, once, and is not reachable from the public constructors.
- **A message larger than the limit**, decided from the fixed header before the body is read: 8 MiB by default, and 16 KiB of header fields.
- **Hostile structure**: arrays longer than the message or than 64 MiB, signatures longer than 255 bytes or nested more than 32 arrays or 32 structs deep, variants nested more than 8 deep, more than 65,536 decoded values in one message, strings that are not UTF-8 or hold a NUL, object paths and names that do not follow the specification, padding that is not zero, a body that does not end where its signature ends, duplicate header fields, a zero serial, an unknown message type or protocol version.
- **File descriptor passing.** A message that carries descriptors is refused.
- **Replies it did not ask for.** Signals and calls from other clients are skipped, at most 64 per exchange, and the exchange fails after that.

## The fake bus

With the `fake` feature, `sysora_dbus::fake` has a bus server for tests: `FakeBus::systemd` serves a list of `FakeUnit` values with the `ListUnits` and `Properties.Get` replies of systemd, and `FakeBus::spawn` runs any handler over a `Session`, so a test can reply with crafted bytes, stall, drip a reply or close the connection. It is test support and is not linked into the agent.

## Verification

The unit tests cover the byte-exact encoding of `Hello`, round trips, every truncation and every single-byte flip of valid messages, hostile replies from the fake bus, the deadline and the refusal of methods. `tests/live.rs` runs the client against the real system bus of the machine it runs on. It is ignored by default because it needs a running `systemd`: `cargo test -p sysora-dbus --test live -- --ignored --nocapture`.
