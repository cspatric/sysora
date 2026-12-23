# Console

The Console is a read-only web view of one tenant of a [Hub](hub.md), started with `sysora hub console`. It shows the fleet, a host with its last status, the incidents of the tenant and one incident with its case file, as plain HTML that the server renders.

It **changes nothing**: it builds only `GET` requests to the Hub through [`sysora-sdk`](../crates/sdk/README.md), serves only `GET`, has no form, no script and no button that acts. It is **not a dashboard builder**: there are no panels to arrange, no queries to write and no series to plot. It **replaces no external tool**: Grafana, an OpenTelemetry backend or a pager keep doing what they do, and the Hub still exports to them. It **needs a Hub**, because the Hub is where fleet data lives; the Console reads one and holds no state of its own.

The decision and its alternatives are in [ADR 0071](adr/0071-the-console-is-a-server-rendered-read-only-view-over-the-sdk.md).

## Run it

```console
$ sysora hub console --socket /run/sysora-hub/api.sock --tenant acme
http://127.0.0.1:8787/
```

With the local socket the tenant is required, because the socket serves every tenant and the Console shows one. Over the network it reads through an operator identity, and the tenant defaults to the one in that identity:

```console
$ sysora hub console --remote hub.example.com:7444 --server-name hub.example.com --identity ~/.config/sysora/alice.pem
```

`--format json` announces the address, the tenant and the Hub as one JSON object, for a script that starts the Console on a free port (`--listen 127.0.0.1:0`). The process stops on SIGINT or SIGTERM and exits 0. The command exists in a build with the `hub` feature, which is the build of the Hub image.

### Who may connect

The Console has **no client authentication**. Anyone who can reach its port reads the tenant, so it listens only on a loopback address or on a Unix socket (`--listen unix:/absolute/path`) and refuses any other address when it starts. To see it from another machine, forward the port through an SSH tunnel, for example `ssh -L 8787:127.0.0.1:8787 server`, or put an authenticating reverse proxy in front of the Unix socket. The Console does not do that for you and does not document a proxy configuration it was not tested with.

A request must carry a `Host` header that names the address the Console is bound to, otherwise the answer is 421, so a web page of another origin cannot read it through a rebound DNS name.

## Pages

| Route | Shows | Hub calls |
| --- | --- | --- |
| `/` | The hosts, 200 per page: last seen, connection, credential, open incidents, governor level. `?after=` continues the list | `hosts` page, `status` |
| `/hosts/{id}` | One host: identity, credential, clock skew and resource labels; the summary of its last status; the models it loaded; the collectors as the agent reported them; model findings in its recent incidents and its incidents | `host`, `host_status`, `incidents` of the host |
| `/incidents` | The incidents, 100 per page, newest first. `?state=open`, `?host=`, `?before=` | `incidents` page |
| `/incidents/{host}/{id}` | One incident with its members, the change, and the case file as hypotheses, evidence and limits when one arrived | `incident`, `case_file` |
| `/unsupported` | What the Console does not do and why | none |
| `/healthz` | `ok`, without calling the Hub | none |

Every page carries a `Server-Timing` header with the time spent waiting for the Hub and the time spent rendering. A page shows at most one page of rows from the Hub, and says so when the Hub sent more.

## Limits

The Console is bounded in every direction. A flag changes a default inside its ceiling, and a value above the ceiling is refused at start.

| Flag | Default | Ceiling | Meaning |
| --- | --- | --- | --- |
| `--listen` | `127.0.0.1:8787` | loopback or `unix:` only | Where it listens |
| `--max-connections` | 32 | 256 | Concurrent connections |
| `--max-per-address` | 8 | 64 | Concurrent connections of one address |
| `--max-upstream` | 2 | 4 | Requests to the Hub in flight at once |
| `--request-timeout` | 10 s | 60 s | One deadline over a whole request |
| `--upstream-timeout` | 5 s | 60 s | One call to the Hub |
| `--hosts-per-page` | 200 | 1,000 | Rows of the fleet page |
| `--incidents-per-page` | 100 | 500 | Rows of the incident page |

The request head is limited to 8 KiB, one request is served per connection, the rendered tree of a status or case file stops at depth 8, 1,500 nodes, 100 items per list and 256 KiB, and the reply of the Hub is read with the SDK bounds. The Console has no configuration file: its flags are the whole interface. The `hub console` row of [the CLI reference](cli.md#hub) lists the connection flags it shares with the other `hub` commands.

## Security

What the Console shows comes from monitored hosts, so every piece of it is treated as hostile text.

| Control | How it holds |
| --- | --- |
| Escaping | Every string from a host or a Hub goes through one function that removes control characters, bounds its length and escapes `&`, `<`, `>`, `"` and `'`. Markup comes only from `&'static str` in the source, so a value cannot become tags |
| Links | A link goes only to a route of the Console, with ids percent-encoded. A value from a host is never an `href` |
| Content-Security-Policy | `default-src 'none'; style-src 'sha256-…'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`. The hash is the SHA-256 of the one embedded stylesheet. There is no script, image, font or connection source |
| Other headers | `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `Cache-Control: no-store`, `Cross-Origin-Resource-Policy` and `Cross-Origin-Opener-Policy: same-origin`, `X-Frame-Options: DENY`, `Permissions-Policy` that turns features off |
| Methods | `GET` only. Any other verb is a 405, an unknown path a 404 and a bad parameter a 400 |
| Tenant | Fixed when the process starts. No request can name another tenant |
| Bounds | The connection, address, upstream, time and size limits above |

The tests attack the listener and the pages with injected markup in every host field (names, labels, summaries, ids, case file text), hostile Hub replies (huge, deeply nested, with a `__proto__` key and with control characters), a client that is too slow, heads and targets over the limit, connections over the caps, foreign `Host` names, other verbs and a request with a body. Seven deliberate breakages of the code (a feed comparison, a redirect check, an escape, the policy, the row clip, the bind rule and the `Host` rule) were each caught by a test.

**Verify:** the policy was checked as text and in tests of the headers. It was not loaded in a real browser, so how a particular browser applies `style-src` with a hash, and that the page renders as intended in it, is not confirmed here.

## What the Console does not show

The page `/unsupported` says the same.

- **Findings.** The Hub stores them but no read route exposes them. They appear only as members of incidents.
- **Shadow records of models.** The uplink does not forward them, so the Hub holds none.
- **Model versions in a case file.** Case file schema 1 does not carry them.
- **Series.** The Hub stores no series values, so the Console draws no chart.
- **Live updates.** A page is a snapshot. Reload it to see the next one. There is no streaming and no script that could poll.
- **More than one tenant, or a change of tenant.** One process shows one tenant.
- **Any action.** No acknowledge, no silence, no revoke, no enrollment.

## Measurements

Measured on 2026-12-23 with `crates/console/tests/measure.rs`, an ignored test, on an Intel Core i7-1165G7 at 2.80 GHz with 8 threads, 20 GB of RAM and Linux 7.0.0-44-generic on x86_64, while other work ran on the machine (load average about 7). The Hub ran in the test process and the Console as the real `sysora` binary. Both were release builds **without** the shipped profile (`lto` off, 16 codegen units) because the shipped profile does not fit the build budget of the machine, so the render times are an upper bound for the shipped binary, not a measurement of it.

The data is generated through real enrollment and the real uplink: every host sends the real `Agent::status()` document of one tick, one case file, and two incidents (one open, with a member from a model, and one resolved). All hosts therefore carry the same status, which is **not** the variety of a real fleet; sizes of a real status depend on the collectors. Each cell is the median of 15 warm requests after one cold one, in milliseconds, as total / waiting for the Hub / render.

| Hosts | Fleet page | Host page | Incidents | Open incidents | Incident with case file |
| --- | --- | --- | --- | --- | --- |
| 10 | 6.1 KB, 101.9 / 95.3 / 0.20 | 31.8 KB, 153.7 / 146.0 / 0.60 | 11.2 KB, 53.5 / 47.5 / 0.30 | 7.2 KB, 52.2 / 46.1 / 0.20 | 8.8 KB, 101.4 / 91.4 / 0.20 |
| 100 | 34.7 KB, 108.2 / 101.6 / 0.70 | 31.8 KB, 154.6 / 148.4 / 0.70 | 43.5 KB, 69.0 / 62.1 / 0.80 | 46.0 KB, 64.3 / 57.9 / 1.20 | 8.8 KB, 101.5 / 93.7 / 0.20 |
| 1,000 | 66.8 KB (first 200 rows), 113.9 / 107.1 / 1.50 | 31.8 KB, 162.7 / 157.7 / 0.80 | 44.0 KB, 170.6 / 165.1 / 0.90 | 46.6 KB, 123.6 / 118.9 / 1.10 | 8.8 KB, 102.4 / 94.5 / 0.20 |

| Hosts | Whole fleet through the page links | Console resident memory, idle, after the requests, peak |
| --- | --- | --- |
| 10 | 1 page, 6.7 KB, 102.3 ms | 6.8 MB, 7.6 MB, 7.6 MB |
| 100 | 1 page, 35.2 KB, 113.5 ms | 6.9 MB, 7.6 MB, 7.7 MB |
| 1,000 | 5 pages, 336.7 KB, 628.5 ms | 7.0 MB, 7.8 MB, 8.0 MB |

What it says: rendering takes at most about 3 ms in the worst request seen (the largest median is 1.5 ms), and nearly all of the latency is the Hub. Every call to the Hub costs about 50 ms because the accept loops of the Hub poll every 50 ms (`ACCEPT_POLL` in `crates/hub/src/hub.rs`), and a fleet page makes two calls, a host page three and an incident page with its case file two. The page size is bounded, so a page does not grow with the fleet beyond its first 200 hosts, and the memory of the Console stays under 8 MB in these runs. The incident list at 1,000 hosts was the slowest page (median 171 ms, a maximum of 251 ms), all of it waiting for the Hub; the runs do not say why.

Not measured: a real fleet's status documents, concurrent browsers, a Hub on another machine, the shipped release profile, and the musl build.

### How it was measured

```console
$ cargo build --release -p sysora-cli --features hub
$ SYSORA_BIN=target/release/sysora MEASURE_OUT=/tmp/console-measure.txt \
    cargo test --release -p sysora-console --test measure -- --ignored --nocapture
```

Filling 1,110 hosts through enrollment took 332 s on this machine, so the test takes minutes.

The Node client has a cross-check against a real Hub in the same style: `SYSORA_NODE=/path/to/node cargo test -p sysora-sdk --test node -- --ignored`, see [the package page](../packages/sdk/README.md#tests).

## Not built

- Authentication, TLS and a listener on a public address. The Console refuses them rather than offer them without a design and a threat analysis.
- Several tenants in one process, and a tenant switcher.
- A findings page, a series chart and a model page, for the reasons above.
- Live updates.
- A test in a real browser, see **Verify** above.
