# @sysora/sdk

A typed, bounded and read-only client of the [Sysora Hub](https://github.com/cspatric/sysora/blob/main/docs/hub.md) read API for Node.js, for programs that want to see what a Hub holds. It has no call that writes, enrolls, revokes or tests anything, and the Hub routes that do so are not reachable through it. It is the Node counterpart of the Rust crate `sysora-sdk` and reads the same routes with the same bounds.

It has no runtime dependency, is an ES module, and needs Node.js 20 or later. Its types are written by hand in `types/index.d.ts`, so a TypeScript project gets them without a build step.

## Status

This package is **not published to npm**. `package.json` is `private` and its version is `0.0.0`. Publishing is an action of a maintainer who holds the publishing key: the maintainer sets the version, removes `private` and publishes, and nothing in the repository or in CI publishes it. Until then, install it from a checkout:

```console
$ npm install /path/to/sysora/packages/sdk
```

## Connect

| Target | Constructor | Scope |
| --- | --- | --- |
| The Unix socket of the Hub, local only | `Client.unix(socket, tenant)` | One tenant that the caller names. The socket itself can read every tenant, so only a user who may use it can build this client |
| The operator listener over mutual TLS 1.3 | `Client.remote({ address, serverName, identity })` or `Client.remoteFromFile(address, serverName, path)` | The tenant of the operator credential. The Hub takes it from the credential row and answers 403 for another one |

An operator identity is the file that `sysora hub join --role operator` writes, see [operators over the network](https://github.com/cspatric/sysora/blob/main/docs/hub.md#operators-over-the-network). It must have mode `0600` and be at most 64 KiB. The Hub is trusted only through the pin in that file, and the client certificate is the identity. Nothing prints, logs or stores a credential: `toJSON` and the inspection of a client show the fingerprint of the certificate and never the key.

```js
import { Client } from '@sysora/sdk';

const client = await Client.remoteFromFile('hub.example.com:7444', 'hub.example.com', 'alice.pem');
const { items: hosts } = await client.hosts();
for (const host of hosts) {
  console.log(host.host_id, host.name);
}
const open = await client.incidents({ openOnly: true });
console.log(open.items.length, 'open incidents, truncated:', open.truncated);

const local = Client.unix('/run/sysora-hub/api.sock', 'acme');
console.log(await local.status());
```

`credentialTenant` returns the tenant that the identity file names, for display. The Hub decides which tenant a request reads.

## Reads

| Method | Route | Notes |
| --- | --- | --- |
| `status()`, `tenants()` | `/v1/status`, `/v1/tenants` | |
| `hostsPage(after)`, `hosts()`, `host(id)` | `/v1/hosts` | `hosts()` follows the cursor until the last page or the total bound |
| `hostStatus(id)` | `/v1/hosts/status` | `null` when the host never sent a status |
| `incidentsPage(query, before)`, `incidents(query)`, `incident(host, id)` | `/v1/incidents` | Newest first, paged with a cursor. `query` takes `host` and `openOnly` |
| `caseFile(host, id)` | `/v1/cases` | `null` when no case file arrived. `caseDocument(caseFile)` returns the schema 1 document as an object, or `null` |
| `follow(query, start)` | `/v1/incidents?since=` | Polls a change feed ordered by arrival at the Hub |

Findings are stored by the Hub but no read route exposes them, so the client has no call for them. `withTenant` and `withLimits` return a new client and leave the first one as it was.

## Following changes

`follow` is polling, not a stream. The cursor orders incident changes by the time the Hub received them, so a record that a host delivered late after a partition is still seen. `'head'` starts from now, `'beginning'` from the oldest incident the Hub holds, and `{ cursor }` continues an earlier run. A poll that fails leaves the cursor where it was, and a poll waits until `followIntervalMs` has passed since the previous one.

```js
const controller = new AbortController();
const follower = client.follow({ openOnly: false }, 'head');
for await (const batch of follower.changes({ signal: controller.signal })) {
  for (const incident of batch) {
    console.log(incident.host_id, incident.id, incident.state);
  }
}
```

## Bounds

Every bound is in the limits of a client, is validated, and has a hard ceiling that no setting can pass. A value outside its range is an error of kind `config`.

| Bound | Name | Default | Ceiling |
| --- | --- | --- | --- |
| Page size | `pageSize` | 100 | 1,000 |
| Items in one listing | `maxItems` | 10,000 | 100,000 |
| Reply body | `maxBodyBytes` | 16 MiB | 64 MiB |
| Reply head | `maxHeadBytes` | 16 KiB | 64 KiB |
| Connect timeout | `connectTimeoutMs` | 5 s | 300 s |
| Request timeout | `requestTimeoutMs` | 10 s | 300 s |
| Body timeout | `bodyTimeoutMs` | 20 s | 300 s |
| Interval of `follow` | `followIntervalMs` | 5 s | from 500 ms (the floor) to 1 h |

A listing that stops at the total bound says so in `truncated`. The reply must carry a `Content-Length`; chunked and compressed replies, redirects and interim responses are refused, and a body that declares more than the bound is refused before it is read. The client never follows a redirect, so a Hub cannot send it to another address. Ids are at most 128 bytes, a tenant is `[A-Za-z0-9._-]` and at most 64 characters, and cursors are at most 1,024 bytes.

## Errors

Every failure is an `SdkError` with a `code`: `config`, `connect`, `transport` (the TLS failure, including a pin or name that does not match), `timeout` (with the `phase`: connect, request or body), `io`, `too_large`, `protocol`, `redirect`, `status`, `forbidden` (403: the credential or the tenant is refused) and `json`. The text the Hub sends in an error reply is cut to 200 characters and loses its control characters before it enters an error, and it is also kept apart in `hubMessage`.

## How the Hub is verified

The Rust client checks the Hub certificate against the pin before it sends its own certificate. Node cannot do the same: a `tls` socket cannot trust one certificate by its hash during the handshake, so this client lets the handshake finish and checks the Hub before it writes a single byte of the request. The check is done in `src/pin.js` and requires all of the following:

- TLS 1.3 and the ALPN protocol `http/1.1`.
- A certificate in the chain that the Hub presents whose SHA-256 is the pin of the identity, that is a certificate authority, and that signed the leaf. Only certificates that link to the leaf by issuer are visible to Node, so an unrelated authority that a server attaches is never trusted.
- The leaf is inside its validity period, is not restricted to another extended key usage than server authentication, and is valid for the server name that the caller gave.

If any of these fails, the socket is destroyed and the error is of kind `transport`. **Limit:** because the client certificate is sent during the handshake, before this check can run, a server that is not the pinned Hub learns the host id and the tenant of the identity from its certificate. The certificate is not a secret, and the signature of the handshake cannot be replayed to another server, but the key is never exposed and no request is sent. [ADR 0072](https://github.com/cspatric/sysora/blob/main/docs/adr/0072-the-npm-sdk-checks-the-pinned-hub-after-the-handshake.md) records the decision.

## Tests

The tests use `node:test` and no other package. They start mock servers on a Unix socket and on loopback TLS, with certificates that the tests generate at run time with the `openssl` command line (a test is skipped with a message when `openssl` is missing, and no certificate or key is stored in the repository), and run from the root of the repository:

```console
$ node --test packages/sdk/test/*.test.js
```

They cover the happy paths, paging, the change feed, every bound, hostile servers (oversized heads and bodies, slow replies, redirects, interim and chunked replies, bad JSON and malformed cursors), the pin and name checks with impostors, that no byte of a request is written before the pin check, that the package has no call that writes, no comment and no dependency, that the types match the exports, and that `npm pack` carries only the sources, the types, this file and the licence.

The CI job `npm` runs them on Node 20, 22 and 24. A cross-check against a real Hub is an ignored test of the Rust crate, which runs this client and the Rust client against the same Hub, over the Unix socket and over the operator listener, and also checks that a tampered pin is refused: `SYSORA_NODE=/path/to/node cargo test -p sysora-sdk --test node -- --ignored`. It is a manual step and is not part of CI.

## What it does not do

- It has no write call and no way to reach the routes that enroll, revoke, list operators, send test notifications or read the pin.
- It does not stream. `follow` polls.
- It does not read findings, series values or the shadow records of models: the Hub exposes none of them.
- It has no TypeScript sources: the types are hand-written and checked against the exports by a test, not by the compiler.
- It is not published.
