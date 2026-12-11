# 0005. One monorepo, licensed under Apache-2.0

- **Status:** Accepted
- **Date:** 2026-12-11
- **Deciders:** Project owner

## Context

Sysora has several components: the Rust core (agent, CLI, Hub), the micro-agents and models, a Lab and benchmarks, an npm CLI and SDK, documentation, and later a Console. The question was whether each one needs its own repository, and which license applies.

The components depend on each other. Changing the output format of a model touches the agent, the inference code, the tests, the benchmarks and the documentation, and those changes should be made and reviewed together.

The project owner created [github.com/cspatric/sysora](https://github.com/cspatric/sysora) with the Apache-2.0 license and asked to start there.

## Decision

We will keep **one repository**, `cspatric/sysora`, for all components, and license Sysora's own work under **Apache-2.0**.

- **Monorepo.** Each component is meant to stay independently buildable, testable and publishable (a Cargo workspace for Rust, a separate Python project for AI work, later an npm package), while sharing one history, one CI and one issue tracker.
- **Large artifacts stay out of git.** Model weights and datasets are published to a model registry such as Hugging Face, or to release storage, and are referenced by revision and hash. The repository holds code, documentation, tests and small fixtures only.
- **License of Sysora's own work.** Code and documentation are Apache-2.0, with the standard text in [LICENSE](../../LICENSE) at the repository root. Contributions are accepted under the same license, as section 5 of Apache-2.0 provides, unless the contributor states otherwise.
- **Models and datasets.** Weights that Sysora trains from scratch are intended to be released under Apache-2.0 too, each with a model card that states its license. A derivative of a third-party model keeps the upstream terms and the redistribution obligations described in [third-party-models.md](../third-party-models.md). Dataset licenses need their own review and are not decided here.

## Alternatives considered

- **One repository per component** (core, models, Lab, Bench, website, Console) — useful once teams, release cadences or permissions diverge. None of that applies yet, and a change that crosses components would need coordinated pull requests in several repositories. Splitting later remains possible, for example into a GitHub organization.
- **A different license** — MIT is simpler but has no explicit patent grant. Copyleft licenses can discourage adoption by the infrastructure teams Sysora is aimed at. Every model shortlisted so far also declares Apache-2.0, which keeps redistribution simple. This comparison is the author's reasoning, not something taken from the specification.

## Consequences

- **Positive:** one CI, atomic changes across components, simple versioning, and the whole architecture in one place for contributors and tools. Users get an explicit patent grant.
- **Negative:** a single tag has to drive several kinds of release (crates, npm, model registry, container images), which needs care. The repository has to stay small, so the release pipeline must fetch weights from outside git.
- **Follow-ups:**
  - Set `license = "Apache-2.0"` and the repository URL in every Cargo and Python manifest.
  - Decide whether a `NOTICE` file or per-file headers are wanted, and under whose name. The Apache-2.0 appendix leaves the copyright owner blank, and this ADR does not choose one.
  - Package names on npm, crates.io, Hugging Face and container registries are **unverified**.
  - Tooling suggested during the discussion (pnpm workspaces, uv, a TypeScript SDK, `sysora-*` crate names, a `packages/` directory) is **not adopted yet**. Decide when those packages exist.
  - Have dependency, model and dataset licenses reviewed before the first release.
