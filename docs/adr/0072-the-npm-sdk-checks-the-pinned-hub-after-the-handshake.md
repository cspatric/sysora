# 0072. The npm SDK is a dependency-free read-only client that checks the pinned Hub after the handshake

- **Status:** Accepted
- **Date:** 2026-12-23
- **Deciders:** Project owner

## Context

Programs that want to read a Hub are often written in JavaScript: a script of an operator, a bot, a small internal page. [ADR 0070](0070-a-read-only-sdk-of-the-hub-read-api.md) gave Rust programs a bounded, read-only client. A Node program would otherwise write its own HTTP, its own bounds and its own TLS pinning, and a mistake in the pinning turns a mutual-TLS credential into something that any server can collect.

The repository already ships one npm package, the launcher in `packages/npm`, and its CI job runs `node --test` on Node 20, 22 and 24. The owner publishes to npm with a security key, so nothing automated may publish.

## Decision

1. **A package, `@sysora/sdk`, in `packages/sdk`, with the same surface and the same bounds as the Rust crate.** The same read methods, the same cursors, the same `Limits` with the same defaults and ceilings, the same error kinds, `follow` as polling. It has no call that writes, and a test fixes the exact list of its methods and scans the source for any other HTTP verb.
2. **No runtime dependency, ES modules, Node 20 or later.** The client uses `node:net`, `node:tls`, `node:crypto` and `node:fs` and a hand-written HTTP/1.1 reader with the same refusals as the Rust one: one `Content-Length`, no chunked or compressed body, no interim, folded or redirect reply, a deadline per phase that one byte at a time cannot stretch. A test checks that the manifest declares no dependency and that the source has no comment.
3. **Types are written by hand.** `types/index.d.ts` is the contract, and a test compares it with the exports and with the methods of the client. There is no TypeScript source and no build step, so what is tested is what is published.
4. **The Hub is verified by its pin, after the handshake and before any request byte.** Node cannot ask TLS to trust one certificate by its hash during the handshake, so the socket is opened without chain verification, TLS 1.3 only, ALPN `http/1.1`, and `secureConnect` is followed by `verifyPeer` before anything is written. It requires a certificate in the chain whose SHA-256 is the pin of the identity, that is a CA, that signed the leaf (`checkIssued` and a signature check), a leaf inside its validity period, usable for server authentication, and valid for the server name that the caller gave. Any failure destroys the socket and is a `transport` error. A test uses impostors (another authority, a forged leaf with the pinned authority attached, no authority, another name, a client-only leaf, a certificate that is expired or not yet valid) and asserts that no request byte reached them.
5. **The limit of this design is documented, not hidden.** The Rust client verifies the Hub before it presents its own certificate, because `rustls` does both inside the handshake. In Node the client certificate is sent first. A server that is not the pinned Hub therefore learns the host id and the tenant that the certificate names. The certificate is public by nature, the handshake signature is bound to that session and cannot be replayed elsewhere, the private key never leaves the process and no request is sent, but the property is weaker than the Rust one and the README and [security](../security.md) say so.
6. **Tests generate their own certificates.** The tests call the `openssl` command line at run time to create a CA, a leaf and client certificates in a temporary directory, and skip with a message when it is missing. No key or certificate is committed. Two mock servers, on a Unix socket and on loopback TLS, play the Hub and the hostile cases.
7. **The package is `private` at version `0.0.0`, and publishing is a maintainer action.** The same convention as the launcher source: the maintainer sets the version, removes `private` and publishes with the security key. CI runs the tests and `npm pack` through the test suite, and never publishes.

## Alternatives considered

- **Generate the client from the Rust crate (WebAssembly).** The Rust client needs sockets and `rustls`, so a build would carry a second TLS stack and a native or WASI layer into a package that has to work on Node 20 to 24 with no install step.
- **Depend on a third-party HTTP client.** It would bring a supply chain into a package that holds a credential, and none of them offers the pin, the deadline by phase and the refusals together.
- **Use `rejectUnauthorized: true` with `ca` set to the pinned CA.** The identity holds the hash of the CA, not the CA certificate, and the Hub does not send it out of band, so the client would have to take it from the handshake anyway.
- **`checkServerIdentity` as the only hook.** It runs after the chain is verified by the platform, and with a private CA there is no chain to verify against.
- **Write TypeScript and compile.** A build step is another place where what is tested differs from what is published.

## Consequences

- **Positive:** a Node program reads a tenant with the bounds, the redirect rule and the typed errors of the Rust client, and trusts only the pinned Hub. The package adds nothing to the dependency graph of a project.
- **Negative:** the pin check is code that the project maintains in JavaScript beside the Rust one, and it is weaker in one respect (decision 5). The certificate parsing of Node limits what the check can see: only certificates that link to the leaf by issuer are visible, so an unrelated authority that a server attaches is never used as an anchor, which is the safe direction.
- **Follow-ups:** the package was tested on Node 24 and 22 against mock servers and, as a manual cross-check, against a real Hub; it was not run on Node 20 here, although CI does. A real browser, Deno and Bun are not targets. A change of the Hub certificate layout (for example a chain without the CA) needs a matching change of `verifyPeer`.
