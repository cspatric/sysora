# 0063. The agent sends status snapshots and case files through an optional outbound hook

- **Status:** Accepted
- **Date:** 2026-12-22
- **Deciders:** Project owner

## Context

The Hub stores four kinds of record ([ADR 0040](0040-hub-wire-protocol.md), [ADR 0042](0042-hub-store.md)): findings, incident states, status snapshots and case files. Until now the agent produced only the first two, so the Hub had room for a status and a case file that no agent ever sent. An operator of a fleet wants to see, from the Hub, whether an agent is running, at which governor level, with how many open incidents, and to read the case file of an investigation without logging in to the host.

The constraints come from the rest of the design. The default agent must not change: no thread, no memory and no dependency when the feature is off. The agent never listens, so the Hub cannot ask for a status. A status snapshot is a large document with host detail in it, so it must obey the same privacy rules as everything else that leaves the host, and it must fit the record bound of the protocol. A tick must never wait for the network.

## Decision

1. **`Outbound` is an optional trait of `sysora-agent`** with four calls: `attach` (boot id and resource, once), `status_due` (asked once per tick), `status` (the report, when due) and `case_file` (a finished case file). `AgentBuilder::outbound` installs it. Without one the agent does what it did before and pays nothing. The uplink crate implements it as `HubOutbound`, so the agent crate gains no dependency on the network code. `Investigations::advance` hands the case files it completed to the hook after they were written to disk, so the file on disk is the authority and the hook is a copy.
2. **Three keys in `[hub]`, off or safe by default:** `send_status` (false), `status_period` (60 s, between 10 s and 24 h) and `send_cases` (false). The hook exists only when the Hub is enabled and one of the two sends is on.
3. **Host detail needs the egress policy.** `Config::validate` refuses `send_status` or `send_cases` when the `[privacy]` egress policy does not allow the Hub address, so an address outside the local machine needs an entry in `privacy.allowed_destinations` or `privacy.external_upload = true`. Forwarding findings and incidents is not gated, because it was possible before and a configuration that was valid must stay valid.
4. **A status is level-triggered.** It is the document of `sysora status --json`, passed through the uplink redactor (the strict one drops incident member summaries and masks label values) and then through the text redactor on every string. It is produced only while the link is up: no snapshot is created during an outage, a period skipped because the link was down is counted, and the Hub gets a fresh snapshot after the reconnect instead of a backlog of stale ones. A snapshot that was already queued when the link fell shares the queue and the spool with the records and is delivered in order, and the Hub keeps the newest by sequence.
5. **A document that does not fit is shrunk, not dropped.** The record bound applies (64 KiB by default). The producer empties the largest top-level field that is not protected, one at a time, until it fits, and names what it removed in a top-level `omitted` list. The fields that say whether the agent is alive (`version`, `running`, `pid`, `started_at`, `updated_at`, `interval`, `ticks`, `last_tick`, `stopped_reason`, `governor`, `environment`) are never emptied; a document that still does not fit is not sent and is counted.
6. **A case file is store-and-forward.** It goes into the same queue and spool as findings, under the smaller of the record bound and the case file bound, with the same shrinking (its protected fields are `schema`, `id`, `opened_at`, `trigger`, `policy`, `table_version`, `stop`, `leading`, `leading_belief` and the cost fields), at most 60 per minute with the excess counted. When the spool is full the oldest segment is dropped first, as for every other record.
7. **The Hub keeps the last status of each host.** A snapshot replaces the stored one only when it comes from a new boot or has a higher sequence, so a resent or reordered snapshot never overwrites a newer one. Case files count against the tenant quota (`max_tenant_mb`), a newer copy of the same case replaces the older one, and an identical resend is a duplicate. Before this change a host could fill the disk with case files.
8. **Three counters** report the producers: `agent.hub.status_records_total`, `agent.hub.case_records_total` and `agent.hub.producer_skipped_total`. The uplink statistics also split the skips into the periods without a link, the oversized documents and the rate-limited case files.

A status snapshot of an agent with the default collectors, as the Hub stored it, was measured on 2026-12-22 at 25.0 KB after five rounds and 26.5 KB in a longer run, about 40% of the bound. A producer call took 444 to 823 µs for a status and 254 to 466 µs for a case file of 30,000 bytes of text ([the Hub](../hub.md#what-was-measured)).

## Alternatives considered

- **The Hub asks the agent for its status.** It would need a listening port on every host, which the project refuses ([ADR 0040](0040-hub-wire-protocol.md)).
- **A new `Record` variant on the agent's `Sink`.** Every sink, the JSONL schema and every reader would see a document that is not an event, and a file sink would write host detail that nobody asked it to keep.
- **Keep producing snapshots during an outage and spool them like findings.** After an outage the Hub would receive minutes of stale snapshots that say nothing the last one does not say, and they would use the spool that findings need.
- **Send the case file inside the incident record.** The incident bound is 64 KiB and the case file can be larger, and the incident would grow on every update.
- **Gate on the configuration key only, with no egress check.** A key that was set before the producers existed would silently start sending host detail to a remote Hub.

## Consequences

- **Positive:** the fleet view shows liveness and level without a login, the case file of an investigation is readable from the Hub, the default agent is unchanged, and an agent that sends nothing pays nothing.
- **Negative:** a status is best effort. The Hub has no snapshot for the time of an outage, by design, and a document over the bound loses its largest fields. The strict redaction removes the summary text of incident members, so the Hub shows less than the host does, on purpose. A case file shrunk to fit may lack its largest section.
- **Follow-ups:** the cost of the producers on a host was measured on one machine only ([the Hub](../hub.md#what-was-measured)). A status over a real wide-area link was not tried. If operators want the removed summaries, a per-field allowance in `[hub]` is the place for it, not a global switch.
