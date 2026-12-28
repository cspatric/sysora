# 0071. The Console is a server-rendered, read-only view over the SDK

- **Status:** Accepted
- **Date:** 2026-12-22
- **Deciders:** Project owner

## Context

The Hub holds the state of a fleet: the hosts of a tenant, the last status each one reported, the incidents the hosts opened and the case file of each. Today an operator reads it with `sysora hub` commands that print JSON. A person who wants to look at a fleet, follow a link from a ticket to an incident, or show it to a colleague needs a page.

The page shows text that comes from monitored hosts: host names, the labels of resources, the reasons of collectors, the titles and members of incidents, the explanations of a case file. A host that has been compromised, or a user of a monitored system who controls a process name, controls that text. A viewer that renders it badly is a way into the browser of the operator, who is the person with the credential of the Hub.

The Console is not a dashboard builder, it does not replace a metrics or log tool, and it does not change anything. It exists so that what the Hub already knows can be read without a terminal.

## Decision

1. **A crate, `sysora-console`, and a command, `sysora hub console`.** The crate reads the Hub only through `sysora-sdk` ([ADR 0070](0070-a-read-only-sdk-of-the-hub-read-api.md)). It opens no store, holds no state between requests and has no credential of its own beyond the SDK client's. One process serves one tenant, fixed when it starts; a `tenant` parameter in a request is ignored.
2. **Server-rendered HTML, no JavaScript, no forms.** Every page is a complete document produced on the server for one `GET`. There is no script, no event handler, no external resource, no image, no font and no cookie. The Console answers only `GET`; anything else is `405` with `Allow: GET`.
3. **One path for text.** A page is built with a small `Html` type whose only way to add markup is a `&'static str`, and whose only way to add data is a function that cuts the text to a length in displayed characters, replaces control, bidirectional-override, zero-width and tag characters with a visible `[U+XXXX]`, turns line breaks and tabs into spaces and escapes `& < > " '`. No data of a host is ever put in an attribute other than as escaped text, and none becomes a URL: links are made only from the Console's own routes, with ids percent-encoded as path segments. Error pages are fixed text and never repeat any part of the request.
4. **A strict policy.** Each response carries `Content-Security-Policy: default-src 'none'; style-src 'sha256-<hash of the stylesheet>'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`. The stylesheet is part of the binary and embedded in the page; its hash is computed when the Console starts, so the policy cannot drift from the file. The responses also carry `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `Cache-Control: no-store`, `Cross-Origin-Resource-Policy: same-origin`, `Cross-Origin-Opener-Policy: same-origin`, `X-Frame-Options: DENY` and a `Permissions-Policy` that turns every feature off.
5. **No network bind.** The Console listens on a loopback address (default `127.0.0.1:8787`) or on a Unix socket (`unix:/absolute/path`, mode 0600 in a directory that only its owner can enter, the same user as peer). An address that is not a loopback address is refused when the settings are validated, whatever the caller types, because the Console has no client authentication of its own. Reaching it from another machine is done with SSH port forwarding or with a reverse proxy that authenticates and terminates TLS. The `Host` header of a request must be the loopback name and port the Console is bound to, otherwise the answer is `421`, so that a web page on another site cannot reach it through DNS rebinding.
6. **Bounded on every side.** A hand-written HTTP/1.1 parser reads one request of at most 8 KiB with a deadline, answers it and closes the connection. There are at most 32 connections at a time, 8 from one address, and at most 2 requests waiting for the Hub at a time. Each Hub request has its own timeout. A list shows at most 200 hosts or 100 incidents per page and continues with an opaque cursor; the case file and the status of a host are drawn by a tree renderer that stops at a depth of 8, 1500 nodes, 100 items in a list and 256 KiB, with strings cut at 300 characters. A Hub that sends more rows than it was asked for gets a note on the page and the rows are cut, so a lying Hub cannot make a page larger.
7. **Only what the Hub holds.** The Console shows hosts, the last status, incidents with their members and timeline, and the case file. It has no series, no findings list, no shadow records and no model versions, because the Hub does not hold them ([ADR 0070](0070-a-read-only-sdk-of-the-hub-read-api.md) item 8). The page `/unsupported` says so, with the reason for each. A value that is missing is shown as "no data", never as zero.
8. **Flags, not a file.** The Console is configured with flags of `sysora hub console` and with the limits of `ConsoleSettings`. It does not read a configuration file in this release.
9. **Plain presentation.** The design is flat, has no borders, shadows or boxed cards, and no meaning is carried by color alone: severity and state are always written as words.

## Alternatives considered

- **A single-page application.** It needs a script, a build chain and a policy that allows script, which removes the strongest defence the Console has against the text it renders.
- **A template engine crate with automatic escaping.** It would remove part of the code, but the `Html` type already separates static markup from data by type, the pages are small, and a new dependency on the path that renders hostile text would have to be reviewed for what it does with a raw-output marker. This is a trade-off, not a measured result.
- **An asynchronous web framework.** The workspace has no async runtime. A GET-only server that reads a bounded head and answers once is a small amount of code that is fully tested here against hostile requests; the framework would add much more code than that.
- **A network listener with its own login.** A login needs sessions, password or token storage, rate limiting and TLS. None of this exists, and a half-built one is worse than none. The loopback bind with forwarding or an authenticating proxy gives the operator a known tool for each.
- **Reuse the operator mTLS listener of the Hub for browsers.** It would need client certificates in a browser, which is a product of its own, and it would put a rendering surface on the process that holds the store.
- **Refresh with a script or a meta refresh.** A page that reloads itself hides the time of the data and keeps a connection to the Hub busy for nothing. The footer shows when the page was rendered.

## Consequences

- **Positive:** the page that renders hostile text has no script, no external load and no way to submit anything, and a bug in escaping would still meet a policy that forbids what an attacker needs. The Console cannot be started on a public address by mistake.
- **Negative:** one tenant per process; a person with several tenants starts several Consoles. No live update. No access from another machine without forwarding or a proxy. Two Hub requests per page at most, each over a new connection.
- **Follow-ups:** the tests check the structure of every page with a scanner and the policy as text, and they recompute the hash of the stylesheet from the served page. No real browser was used here, so the behaviour of the policy in a browser is **Verify**. Client authentication on the Console itself, a configuration file, a findings page and a series page are not built, and each needs its own decision.
