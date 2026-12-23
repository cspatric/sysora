# sysora-console

A read-only, server-rendered view of one tenant of a [Sysora Hub](../../docs/hub.md). It is a client of the Hub through [`sysora-sdk`](../sdk/README.md) and never opens the Hub store. The pages are HTML and CSS with no JavaScript at all. The agent does not link it, and the command that runs it is `sysora hub console` (see [the Console page](../../docs/console.md)).

```rust,no_run
use sysora_console::{Console, ConsoleSettings, Listen};
use sysora_sdk::Client;

let client = Client::unix("/run/sysora/hub/api.sock", "acme")?;
let settings = ConsoleSettings::new(Listen::parse("127.0.0.1:8787")?);
let console = Console::start(&client, &settings)?;
println!("{:?}", console.local_address());
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Pages

| Path | What it shows |
| --- | --- |
| `/` | The hosts of the tenant, paged by host id with `?after=`: connected or not, last seen, agent version, open incidents, level, age of the last status document |
| `/hosts/{id}` | One host: identity, the last status document, the model section, the series and collector counts the agent reported, model findings of its recent incidents, its incidents and the whole status document as a bounded tree |
| `/incidents` | Incidents newest first, paged with `?before=`, filtered by `?host=` and `?state=open` |
| `/incidents/{host}/{id}` | One incident: summary, a timeline of what is known, its findings, and the case file with hypotheses, ruled-out causes, evidence and probes |
| `/unsupported` | What the Console does not show and why |
| `/healthz` | `ok` as plain text |

A value that a host never reported reads `no data`, never zero.

## What it is built to survive

Every string on a page came from a monitored host or from a Hub, so none is trusted.

- **Escaping.** Dynamic text goes through one function that cuts it to a fixed length, replaces control characters, bidirectional controls, zero-width and tag characters with a visible `[U+XXXX]` marker, and escapes `& < > " '`. Markup comes only from string literals in the code.
- **Links.** A link is built from the Console's own routes and percent-encoded identifiers. No host-supplied text becomes a URL, so `javascript:` and `data:` values are only ever text.
- **Policy.** Every response carries `Content-Security-Policy: default-src 'none'; style-src 'sha256-…'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`, where the hash is that of the embedded stylesheet (3 KiB at most), plus `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `Cache-Control: no-store`, cross-origin resource and opener policies and `X-Frame-Options: DENY`. It sets no cookie.
- **Bounds.** Documents are rendered as trees of at most depth 8, 1,500 nodes, 100 items per list and 256 KiB; rows per page, connections, connections per address, request size and time, and concurrent calls to the Hub are all limits with a default and a hard ceiling (`Limits`).
- **Access.** It listens only on a Unix socket (mode 0600, directory 0700, same-user peers) or on a loopback address, and refuses any other address when it starts, because it has no client authentication of its own. On loopback it also refuses a `Host` header that is not its own, which stops a web page from reaching it through DNS rebinding. It answers `GET` only, one request per connection.
- **Scope.** The tenant is fixed when it starts. A request cannot name another one.

The decision is [ADR 0071](../../docs/adr/0071-the-console-is-a-server-rendered-read-only-view-over-the-sdk.md).
