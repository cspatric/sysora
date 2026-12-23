# 0041. Hub credentials: a private CA, one-time enrollment tokens and certificates bound to a tenant

- **Status:** Accepted
- **Date:** 2026-12-18
- **Deciders:** Project owner

## Context

[ADR 0040](0040-hub-wire-protocol.md) fixes the channel: TLS 1.3 with mutual authentication, one identity per host, no plaintext mode. This record decides where the identities come from, how a host obtains one, how the Hub tells which tenant a connection belongs to, and how an identity is ended or renewed. The requirements are [SR-38 to SR-42](../security.md) and the multi-tenant rules of M10: a tenant must never see another tenant's data, so the tenant has to come from something the host cannot choose.

## Decision

1. **The Hub is its own certificate authority.** At first start it creates an ECDSA P-256 key and a self-signed CA under `<data_dir>/pki/`. The directory is `0700` and the key `0600`, and the Hub refuses to start when they are looser. The server certificate is regenerated at every start, signed by the CA, valid 365 days, for the names in `server_names`. Certificates are produced with `rcgen` on the `ring` provider.
2. **The agent pins the CA, not a name.** The SHA-256 of the CA certificate (the *pin*) is part of the enrollment token and is stored in the identity file. The agent accepts a Hub only when the chain ends in a CA with that pin, so a public CA, a stolen DNS name or a hostile network cannot stand in for the Hub.
3. **Enrollment uses a one-time token.** `sysora hub enroll --tenant T` creates `sysora1.<pin hex>.<secret hex>`. The Hub stores only `sha256(secret)` and an expiry (`token_ttl`, default 1 hour). The token is consumed atomically by the first valid use. The agent generates its own key, so the private key never leaves the host. It sends the public key with a proof of possession, a signature over `"sysora-enroll-v1" || sha256(secret) || pin || public key`, and the Hub issues a certificate for exactly that key. Enrollment runs on the ALPN protocol `sysora-enroll/1` with server authentication only.
4. **Failed enrollment is rate limited.** After five failed attempts in 60 seconds an address gets `RateLimited` for the rest of the window. The table is bounded at 4,096 addresses.
5. **The tenant comes from the credential, never from a message.** The Hub keeps a directory keyed by the SHA-256 of the certificate DER, mapping to `(tenant, host_id, state, not_after, renew_after, valid_until)`. A connection is attributed to the tenant and host of its directory row. No frame carries a tenant, so a host cannot claim one.
6. **Revocation is enforced where it counts.** The TLS verifier asks the directory at the handshake, so a revoked or unknown certificate never reaches the session code. A live session re-checks its credential at least once a second and ends with `Revoked` when the state changed. `sysora hub revoke` marks every credential of a host revoked.
7. **Renewal happens over the existing mutual TLS session.** The identity records `renew_after`. The agent sends a `RenewRequest` with a fresh public key and a signature over `"sysora-renew-v1" || session id || pin || public key`, receives a new certificate and writes the identity file atomically. The old credential stays valid for `renewal_grace` (default 24 hours) so that a lost response does not lock the host out, then it is retired. The default lifetime is 90 days (`credential_lifetime`).
8. **TLS settings.** TLS 1.3 only. Session tickets and resumption are disabled on the server, and a test checks that a second connection performs a full handshake. The `ring` provider is selected through one function that carries `#[allow(deprecated)]` because rustls 0.23.48 and later deprecate the constructor that returns the `ring` provider; this is the only `allow` of that kind and the alternative, enabling the default `aws-lc-rs` provider, adds a C toolchain to every build.
9. **Secrets never reach logs.** Tokens, keys and the CA key have no `Debug` output that includes them, and errors name the kind of failure, not the value.

## Consequences

- A host that is compromised can be cut off in a second, and the loss is bounded to what the host itself holds. Revocation does not depend on certificate revocation lists or on a clock.
- The Hub is a high-value target: whoever reads `pki/ca.key` can mint identities for any tenant. The key is a file with `0600` permissions in this version. Hardware or external key storage is not built.
- The pin travels in the token, so the token is secret enough: it is single use and short lived, but an interceptor that reads it before the host can enroll in its place. The token should travel over a channel the operator already trusts.
- Operator roles in certificates are not built. The read API is local to the Hub host ([ADR 0042](0042-hub-store.md)).
- A certificate authority per Hub means a Hub that loses `pki/` loses every identity. Backup of `data_dir` covers it.

## Alternatives considered

- **Public CA or a cluster CA (cert-manager, SPIFFE).** Good for fleets that already run one, but it makes a Hub depend on infrastructure a small operator does not have, and it cannot carry the tenant. Importing an external CA is a later option and does not conflict with this design.
- **Bearer tokens over TLS with server authentication only.** Simpler, but a leaked token is a long-lived identity and there is no proof of possession of a key.
- **Trust on first use of the Hub certificate.** Weaker than pinning the CA from a token the operator copied over a trusted channel.
- **Tenant as a field of the Hello message.** Rejected: the host would choose its own tenant.
