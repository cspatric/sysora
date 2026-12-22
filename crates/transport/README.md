# sysora-transport

The link between a Sysora agent and the Hub: TLS 1.3 with mutual authentication, framed message
streams over it, and the agent-side credential handling. It is built only into binaries that
talk to a Hub; the host agent without a Hub setting does not link it.

What it provides:

- **TLS configuration** with rustls and the `ring` provider, TLS 1.3 only, no OpenSSL and no
  plaintext fallback. The Hub accepts two protocols on one port, chosen from the ALPN offer:
  `sysora-hub/1`, which requires a client certificate, and `sysora-enroll/1`, which does not,
  because the agent has no certificate yet.
- **Pinned Hub identity.** The agent trusts one thing: the SHA-256 fingerprint of the Hub CA
  certificate. The Hub sends its chain, the verifier finds the certificate with that
  fingerprint and uses it as the only trust anchor for the server certificate and its name.
- **Credential checks at the handshake.** The Hub side wraps the chain verification with a
  lookup in a `CredentialDirectory` keyed by the SHA-256 of the client certificate. A revoked,
  retired or unknown certificate, or one with the wrong role, fails the handshake. Session
  resumption and tickets are disabled so a revocation cannot be bypassed by resuming.
- **A client-authenticated byte stream.** `StreamEndpoint` is the same server for a plain byte stream with the ALPN `http/1.1`: it demands a client certificate signed by the Hub CA, looks it up in the same `CredentialDirectory`, so role, revocation and retirement are checked the same way, and runs the handshake under one total deadline. The Hub uses it for the operator listener. `open_stream` is the client side. `SecureStream` closes with `close_notify` and a bounded drain.
- **Framed streams.** `StreamLink` reads and writes the frames of
  [sysora-protocol](../protocol/README.md). It validates a header before reading the payload,
  grows the receive buffer only as bytes arrive and survives read timeouts at any point of a
  frame. Memory per connection is bounded by the negotiated frame size.
- **Enrollment and renewal.** An enrollment token is `sysora1.<hub pin>.<secret>`: the pin is
  public, the secret is shown once and only its SHA-256 is stored by the Hub. The agent makes
  its own key pair, signs a transcript that binds the token hash, the Hub pin and the public key,
  and receives a certificate for that key. The private key never leaves the host. Renewal uses
  the same proof on an open session.
- **Identity file.** The agent keeps its key, certificate and metadata in one PEM file, written
  atomically with mode `0600`; a file readable by other users is refused.

With the `testing` feature the crate also offers an in-memory `Link`, a scripted fault
injector for messages (drop, duplicate, hold and reorder, disconnect) and a loopback TCP proxy
that can add delay, hold traffic (a partition) and cut connections. They are never part of a
release build.

The decision records are [ADR 0040](../../docs/adr/0040-hub-wire-protocol.md) for the protocol
and [ADR 0041](../../docs/adr/0041-hub-credentials-and-enrollment.md) for the credential model.
