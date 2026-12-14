# Naming and availability

This page records whether the name Sysora, and the names that follow from it, can be used for packages, an organization and a domain, and what else already carries the name. It answers an open question of the [roadmap](roadmap.md#open-questions).

> These are lookups made on 2026-12-11 against public registries and websites. Availability changes by the hour. A registry lookup says nothing about trademarks, and this page is not legal advice.
>
> Since the lookups, on 2026-12-14, the project published the pre-release `0.1.0-alpha.1`: the npm packages `sysora`, `@sysora/cli-linux-x64` and `@sysora/cli-linux-arm64`, the image `ghcr.io/cspatric/sysora` and a GitHub release. Those npm names are now taken by the project. The other results below are unchanged, and the trademark search has not been made.

## Summary

| Where | Result |
|---|---|
| crates.io | The name `sysora` and ten `sysora-*` names, among them nine of the ten crates of the workspace, were free on 2026-12-11. `sysora-prompt`, the tenth crate, was added later and is not checked |
| npm | `sysora`, `sysora-cli`, `@sysora/sdk` and `@sysora/cli` were free on 2026-12-11. Whether the `@sysora` scope existed could not be determined. Since 2026-12-14 the project publishes `sysora` and two packages in the `@sysora` scope |
| PyPI | `sysora` and `sysora-ml` are free |
| Hugging Face | No account or organization named `sysora`, and no models under that author |
| Docker Hub | No organization, user or `sysora/hub` repository |
| GitHub | `github.com/sysora` is taken, by a personal account created in 2020 that has one public repository |
| Domains | `sysora.com`, `.dev`, `.org`, `.ai`, `.app`, `.net`, `.com.br` and `.io` are all registered |
| Other products | At least three unrelated products or businesses use the name Sysora, one of them for software that runs on Linux |
| Trademarks | Not searched |

The free names are a window and not a right. Nobody holds them for the project until it publishes or reserves them.

## Package registries

How it was checked: the public API of each registry, where a 404 means that no such package, user or organization exists, and a search for the name.

| Registry | Names checked | Result |
|---|---|---|
| crates.io | `sysora`, `sysora-core`, `sysora-agent`, `sysora-cli`, `sysora-telemetry`, `sysora-event-engine`, `sysora-collectors`, `sysora-cloud`, `sysora-host`, `sysora-models`, `sysora-observers` | All free. A search for `sysora` returns nothing. `sysora-prompt` is not in this list: the crate was added after the lookups, and its name is not checked |
| npm | `sysora`, `sysora-cli`, `@sysora/sdk`, `@sysora/cli` | Free on 2026-12-11. A search for `sysora` returned nothing. The organization page is blocked for automated requests, so a `@sysora` scope could have existed without any package in it. The project published `sysora`, `@sysora/cli-linux-x64` and `@sysora/cli-linux-arm64` on 2026-12-14 |
| PyPI | `sysora`, `sysora-ml` | Free |
| Hugging Face | `sysora` as a user or organization | Free |
| Docker Hub | Organization `sysora`, user `sysora`, repository `sysora/hub` | Free |

Planned publications that depend on these names are the Rust crates, the `sysora` npm package and its SDK, the models and datasets on Hugging Face, and the Hub image. The workspace has ten crates today and each becomes a crates.io name if it is published. Nine of them were checked, and `sysora-prompt` was not. Crate names that are not yet needed, such as `sysora-hub` and `sysora-harness`, were not checked.

Publishing a placeholder to reserve a name is a public action that someone has to choose to take. It is not done here.

## GitHub

The repository lives at `github.com/cspatric/sysora`, which is not affected. The `sysora` account name is a personal account that is taken, so an organization with that name is not available. Candidate organization names that were free on 2026-12-11: `sysora-project`, `sysora-oss`, `sysoraproject`, `sysora-io` and `sysora-labs`. `sysora-dev` is taken. Moving to an organization is optional and is not needed while there is one repository ([ADR 0005](adr/0005-single-monorepo-under-apache-2-0.md)).

## Domains

All of the common domains are registered. A page was fetched from each to see what the name is used for.

| Domain | What it serves |
|---|---|
| sysora.io | A business solutions consultancy, in Spanish. The common registration lookup service wrongly reported it as unregistered, and the domain name system and the registry's own service show that it is registered |
| sysora.app | A product called Sysora Office Kit, advertised for Windows, Ubuntu and Linux, and macOS |
| sysora.com.br | A Brazilian customer, scheduling and messaging product |
| sysora.dev | An unrelated site |
| sysora.org | A page titled "Home" |
| sysora.com, sysora.ai, sysora.net | Registered, with no page title |

The project does not need a domain to work. If one is wanted, a variant such as `sysora-project.org` has to be checked on its own, and nothing about it was looked up.

## Other products with the name

The same word is used by a software product for Windows, Linux and macOS, by a Brazilian business tool and by a consultancy. None of them is observability software, and the Linux one is the most likely to cause confusion in package managers and search results. Whether this is a problem is a legal and a marketing question and not an engineering one.

## Trademarks

No trademark search was made. A proper one covers software and software-as-a-service classes (9 and 42), the jurisdictions where the project will be distributed, and similar names and spellings, in at least these databases:

- the Brazilian register (INPI), if the project will be distributed in Brazil;
- the United States register (USPTO);
- the European Union register (EUIPO);
- the global brand database of WIPO.

Have a qualified person run it before the first public release, together with the licence review of [third-party models](third-party-models.md).

## Options

| Option | For | Against |
|---|---|---|
| Keep Sysora and reserve the remaining registry names | No rename cost, and the npm names are already in use by the project | The GitHub account name and every common domain are taken, three unrelated products share the name, and the trademark position is unknown |
| Keep the repository name and distribute under a qualified name such as `sysora-agent` on registries | Avoids confusion in package search | Still shares the word |
| Choose a different name | Renaming costs less the fewer people use the pre-release | The npm packages and the image of the pre-release have to be deprecated and replaced, the work already done on the name is lost, and a new name needs the same checks |

**Recommendation.** The first pre-release went out on 2026-12-14 before the trademark search, so a rename now costs more than it did a few days ago. Make the search now, and decide between keeping and changing the name with its result. If the name stays, reserve the crates.io and Hugging Face names when the project is ready to maintain them, and not earlier.
