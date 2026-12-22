# 0065. Operators read the Hub over a second listener, and a Hub authority for the executor is not built

- **Status:** Accepted
- **Date:** 2026-12-22
- **Deciders:** Project owner

## Context

The read API of the Hub is a Unix socket with a peer uid check ([ADR 0042](0042-hub-store.md)), and a `tcp:` value for `api_listen` is refused at start-up. That is the right default: the same API enrolls hosts and revokes credentials, so whoever reaches it administers every tenant. It also means that a person on another machine, or a dashboard, cannot read the fleet without a shell on the Hub host.

Separately, [ADR 0036](0036-executor-catalog-and-authority.md) put the decision "may this action run" behind an `Authority` and said that a Hub authority was another implementation and was not built. This change had to decide whether to build it.

## Decision

1. **A second listener for operators, off unless `operator_listen` is set.** It speaks TLS 1.3 only and always demands a client certificate that the Hub's own CA issued with the **operator** role. There is no plain-text network listener. `api_listen` keeps refusing `tcp:`.
2. **The role is in the credential and in the handshake.** The certificate carries the tenant and the role in its subject, and the credential row carries the role. An operator id has the form `op_<name>_<hex>`, which a host id can never equal. A host certificate is refused on the operator listener and an operator certificate cannot open a host session, both at the handshake, before a byte of HTTP is read. Revoked, retired, expired and unknown credentials are refused the same way, through the credential directory that the host listener uses.
3. **An operator reads one tenant.** The tenant of a request comes from the credential row. A `tenant` parameter that names another tenant is a 403 and one that names the own tenant is accepted. There is no way to read, or even list, another tenant.
4. **Read only, six routes.** `GET` of `/v1/status` (version, uptime, the tenant, its connected hosts), `/v1/tenants` (only the own tenant), `/v1/hosts`, `/v1/hosts/status`, `/v1/incidents` and `/v1/cases`. Any other verb is a 405 and any other path a 404. Enrolling, revoking, listing operators, `/v1/pin`, `/v1/notify*` and `/v1/otel*` are on the local socket only, and `sysora hub --remote` refuses them on the client before it connects.
5. **A small parser and hard bounds.** One request per connection, a head of at most 8 KiB, no body and no pipelined bytes, one deadline (`operator_request_timeout`, 10 s) over the handshake, the request and the reply together so a slow client is cut, at most `operator_max_connections` (16) connections and `operator_max_per_address` (4) from one address. Every request is logged with the operator, the tenant, the address, the path and the status.
6. **Enrollment reuses the token flow.** `POST /v1/enroll` takes `role = "operator"`; the operator presents the token on the host listener (`listen`), with proof of possession, and receives a certificate valid for `operator_credential_lifetime` (30 days). No host row is created and a tenant holds at most 64 active operators. There is **no renewal**: an expired operator enrolls again with a new token. A short life with a manual renewal is simpler to reason about than a second renewal path.
7. **A Hub authority for the executor is not built.** The trait exists (`Authority::authorize(&AuthRequest) -> Result<Answer, AuthorityError>`) and the executor treats an unreachable or confused authority as a refusal. What is missing is the transport. A Hub authority needs a request and an answer frame between the agent and the Hub, which is a bump of the wire protocol, and the first message in which the Hub says something to the agent that a host acts on. [ADR 0040](0040-hub-wire-protocol.md) refuses that direction on purpose. It also needs its own threat analysis: an answer bound to the exact action and its arguments, an expiry, protection against replay, and a decision for the case where the Hub is unreachable (deny, as ADR 0036 says). None of that was designed here, and no code in this change can alter a host.

## Alternatives considered

- **Allow `api_listen = "tcp:…"` with client authentication.** The API has the administrative routes and trusts the peer uid, so exposing it would put every tenant's administration on the network behind one certificate check. A second, narrower listener has fewer routes to get wrong.
- **Bearer tokens over TLS with only server authentication.** Tokens leak in logs and shell history, and the Hub would need its own token store. The certificates reuse the CA, the pin, the revocation list and the credential directory that exist.
- **Operator routes on the host listener.** It speaks the framed protocol with another ALPN, and mixing the roles in one accept path makes a role confusion one bug away.
- **Renewal for operator credentials.** Deferred, as above.
- **A tenant-less "fleet operator".** One credential that reads every tenant is the credential that an attacker wants. A person who works for several tenants has one operator identity per tenant.

## Consequences

- **Positive:** a dashboard or a person can read their own tenant from anywhere the network allows, with a credential that can be revoked and that cannot administer anything.
- **Negative:** the listener is one more TCP port to expose and monitor. A tenant sees its own operators only through the local socket. Operator credentials expire in 30 days and are not renewed. The listener serves one request per connection, so a client that polls opens a handshake each time.
- **Follow-ups:** the listener was tested on loopback with generated certificates and a fault-free network. It was not exposed to the internet or load tested with many operators. A Hub authority for the executor needs its own ADR, the protocol change and a threat model before any code.
