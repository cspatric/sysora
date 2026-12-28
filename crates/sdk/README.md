# sysora-sdk

A typed, bounded and read-only client of the [Sysora Hub](../../docs/hub.md) read API, for programs that want to see what the Hub holds. The agent never links it. It has no call that writes, enrolls, revokes or tests anything, and the Hub routes that do so are not reachable through it.

## Connect

| Target | Constructor | Scope |
| --- | --- | --- |
| The Unix socket of the Hub, local only | `Client::unix(path, tenant)` | One tenant that the caller names. The socket itself can read every tenant, so only a user who may use it can build this client |
| The operator listener over mutual TLS 1.3 | `Client::remote(address, server_name, identity)` or `Client::remote_from_file` | The tenant of the operator credential. The Hub takes it from the credential row and answers 403 for another one |

The TLS stack is the one of `sysora-transport`: the Hub is trusted only through the pin in the identity, and the client certificate is the identity. Nothing prints, logs or stores a credential, and `Debug` output of a client shows the fingerprint of the certificate and never the key. `credential_tenant` returns the tenant that the identity file names, for display; the Hub decides which tenant a request reads.

```rust,no_run
use sysora_sdk::{Client, IncidentQuery};

let client = Client::remote_from_file("hub.example.com:7444", "hub.example.com", "alice.pem".as_ref())?;
for host in client.hosts()?.items {
    println!("{} {}", host.host_id, host.name);
}
let open = client.incidents(&IncidentQuery { open_only: true, host: None })?;
println!("{} open incidents, truncated: {}", open.items.len(), open.truncated);
# Ok::<(), sysora_sdk::SdkError>(())
```

## Reads

| Method | Route | Notes |
| --- | --- | --- |
| `status`, `tenants` | `/v1/status`, `/v1/tenants` | |
| `hosts_page`, `hosts`, `host` | `/v1/hosts` | `hosts` follows the cursor until the last page or the total bound |
| `host_status` | `/v1/hosts/status` | `None` when the host never sent a status |
| `incidents_page`, `incidents`, `incident` | `/v1/incidents` | Newest first, paged with a cursor |
| `case_file` | `/v1/cases` | `None` when no case file arrived. `CaseFile::document` gives the typed view of schema 1 |
| `follow` | `/v1/incidents?since=` | Polls a change feed ordered by arrival at the Hub |

Findings are stored by the Hub but no read route exposes them, so the client has no call for them.

## Bounds

Every bound is in `Limits`, is validated, and has a hard ceiling that no setting can pass.

| Bound | Default | Ceiling |
| --- | --- | --- |
| Page size | 100 | 1,000 |
| Items in one listing | 10,000 | 100,000 |
| Reply body | 16 MiB | 64 MiB |
| Reply head | 16 KiB | 64 KiB |
| Connect, request and body timeouts | 5 s, 10 s, 20 s | 300 s each |
| Interval of `follow` | 5 s | from 500 ms (the floor) to 1 h |

A listing that stops at the total bound says so in `Listing::truncated`. The reply must carry a `Content-Length`; chunked and compressed replies, redirects and interim responses are refused, and a body that declares more than the bound is refused before it is read. The client never follows a redirect, so a Hub cannot send it to another address.

`follow` is polling, not a stream. The cursor orders incident changes by the time the Hub received them, so a record that a host delivered late after a partition is still seen. `FollowStart::Head` starts from now, `Beginning` from the oldest incident the Hub holds, and a cursor continues an earlier run. A poll that fails leaves the cursor where it was.

## Errors

`SdkError` separates a configuration mistake, a connection failure, a TLS failure, a timeout (connect, request or body), an oversized reply, a reply the client refuses, a redirect, a status the Hub answered, a refusal of the credential or the tenant, and JSON the client cannot read. The text the Hub sends in an error reply is cut to 200 characters and loses its control characters before it enters an error.

The decision is [ADR 0070](../../docs/adr/0070-a-read-only-sdk-of-the-hub-read-api.md).
