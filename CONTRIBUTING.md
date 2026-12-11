# Contributing

Sysora is currently a documentation-first proposal. Contributions at this stage are mostly to the documentation and the [ADRs](docs/adr/README.md).

## Language

All documentation, code comments, commit messages and issues are written in **English**. The original specification, [Sysora.md](Sysora.md), is in Portuguese and is kept as source material.

## Commit messages

This project uses [Conventional Commits](https://www.conventionalcommits.org/).

```text
<type>(<optional scope>): <short summary in the imperative mood>

<optional body explaining what and why, wrapped at ~72 columns>
```

- Summary: imperative mood, lower case after the type, no trailing period, ideally ≤ 72 characters.
- One logical change per commit.

| Type | Use for |
|---|---|
| `docs` | Documentation only |
| `feat` | A new feature |
| `fix` | A bug fix |
| `refactor` | Code change that neither fixes a bug nor adds a feature |
| `perf` | Performance improvement |
| `test` | Adding or fixing tests |
| `build` | Build system or dependencies |
| `ci` | CI configuration |
| `chore` | Maintenance that does not fit elsewhere |

Examples:

```text
docs(architecture): clarify Hub failure behavior
feat(agent): add cgroups v2 memory collector
docs(adr): propose collection strategy
```

## Documentation conventions

- Be honest about status. Anything not implemented is described as a proposal.
- Present numbers as **targets**, never as results, until measured by a real benchmark.
- Mark external facts that need checking (licenses, name availability, model revisions) as *verify*.
- Do not describe a derived model as pretrained from scratch.
- Record significant decisions as ADRs instead of editing history.

## Architecture Decision Records

Copy [docs/adr/template.md](docs/adr/template.md), number it sequentially, and add it to the ADR index. Do not edit an accepted ADR to change its decision; supersede it with a new one.

## License

Sysora is licensed under [Apache-2.0](LICENSE). Unless you state otherwise, any contribution you submit is licensed under the same terms (section 5 of the license). Record the license of any third-party model, dataset or dependency you add; for models see [docs/third-party-models.md](docs/third-party-models.md).

## Safety

Do not add code or documentation that normalizes privileged actions, package publishing or external data upload without explicit authorization. Fault injection belongs only in the isolated lab, never in production.
