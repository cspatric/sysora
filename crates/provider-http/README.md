# sysora-provider-http

The one HTTP client that the provider adapters share. It is blocking, built on `ureq` with `rustls` and the `ring` crypto provider and the bundled Mozilla root certificates, and it is only linked into a binary when the intelligence feature is on.

```rust
use sysora_provider_http::{check_url, join};

assert!(check_url("https://api.example.com/v1", true).is_ok());
assert!(check_url("http://192.0.2.10:8000/v1", true).is_err());
assert_eq!(join("http://127.0.0.1:11434/", "/api/tags"), "http://127.0.0.1:11434/api/tags");
```

## What it enforces

| Rule | How |
| --- | --- |
| Strict timeouts | Every request has a limit for the whole call, connect included, and a shorter one for the connection. A stalled reply ends as a timeout, whether it stalls before the headers or in the middle of the body. |
| Bounded bodies | A reply is read up to a limit that the caller sets, and an error body up to 16 KiB. A request body is limited to 16 MiB. A line of a stream is limited to 1 MiB. |
| No redirects, no proxy | An endpoint that answers with a redirect is reported as an invalid reply, so a credential is never sent to another host. Proxy settings of the environment are ignored. |
| Certificates are checked | There is no switch to turn the verification off, and a test fails when the source asks for it. |
| Credentials only in headers | A secret is passed as a `Secret` and written into a header at the moment of the call, in a buffer that is zeroed afterwards. The URL cannot hold a user name, a password, a query or a fragment. |
| No credential in clear text | A request that carries a credential to an `http://` URL is refused unless the host is on this machine. |
| Untrusted replies | The text of an error reply is cut, stripped of control characters and passed through a redactor that knows the secrets of the request. A reply that is not valid JSON is reported by position, never by content. |

The client is the only crate besides `sysora-secret` that reads the bytes of a secret.

## What it does not do

- It does not pool connections: each request opens its own, which costs a round trip and keeps a credential off long lived sockets.
- It does not support proxies, client certificates, additional root certificates or HTTP dates in `Retry-After`.
- A request is cancelled before it is sent and between the reads of a stream. A request that is already waiting for the endpoint ends at its timeout.
- The memory that `ureq` copies the header values into is not zeroed.
