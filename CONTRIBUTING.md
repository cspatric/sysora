# Contributing

Sysora is a proposal with one built part: the v0.1 observer agent. The code is a Rust workspace, and contributions to the code, the documentation and the [ADRs](docs/adr/README.md) are welcome. [docs/roadmap.md](docs/roadmap.md) says what is built and what is planned.

## Language

All documentation, commit messages and issues are written in **English**. The code has no comments, see [Development](#development). The original specification, [Sysora.md](Sysora.md), is in Portuguese and is kept as source material.

## Development

### Toolchain

- **Rust.** `rust-toolchain.toml` selects the stable channel with `rustfmt` and `clippy`. The workspace uses edition 2024, and the minimum supported Rust version is 1.89, which CI checks with `cargo check`.
- **Python.** Only `ml/` uses it, with Python 3.11 or newer and [uv](https://docs.astral.sh/uv/). See [ml/README.md](ml/README.md#development) for its tests, `ruff` and `mypy`.
- **Optional tools.** `make deny` needs `cargo-deny`, and `make docker` needs Docker.

### Make targets

`make help` prints this list.

| Target | What it runs |
|---|---|
| `make build` | `cargo build --workspace --locked` |
| `make release` | An optimized build of the `sysora` binary |
| `make test` | Every test and doctest of the workspace |
| `make fmt` | `cargo fmt --all` |
| `make fmt-check` | Fails when the code is not formatted |
| `make lint` | `fmt-check`, then `cargo clippy` with warnings denied |
| `make doc` | `cargo doc` with rustdoc warnings denied |
| `make deny` | `cargo deny check`: licenses, advisories, bans and sources |
| `make run`, `make snapshot` | `sysora run` and `sysora snapshot` through cargo |
| `make footprint` | Builds the release binary and measures its CPU and memory with `scripts/footprint.sh`, see [Observability](docs/observability.md#first-measurement) |
| `make cross-check` | Builds the release binary and compares its metrics with `free`, `df`, `vmstat`, `ss` and `/proc`, and with `iostat` when it is installed, on this host with `scripts/cross-check.sh`, see [Observability](docs/observability.md#cross-checking-the-values) |
| `make docker` | Builds the container image as `ghcr.io/cspatric/sysora:dev` |
| `make clean` | `cargo clean` |

Run `make lint` and `make test` before you open a pull request. The closure test of `sysora-executor` runs `cargo metadata --offline`, which needs every crate of the lockfile in the local cache, including the crates of other platforms that a Linux build does not download. Run `cargo fetch --locked` once, and again whenever `Cargo.lock` changes, before `make test`, and the `test` job of CI does the same. CI runs the same checks, plus `make doc`, `make deny`, the minimum Rust version, the Python checks of `ml/` and the tests of `packages/npm`, in `.github/workflows/ci.yml`. A second workflow, `.github/workflows/nightly.yml`, runs the [robustness test](#the-robustness-test) with many more seeds every day.

### The robustness test

`crates/collectors/tests/robustness.rs` damages the files that the collectors read and checks that nothing breaks. For each seed it writes a fake host into a temporary directory and runs the collectors for three rounds. Before each round it applies one to six mutations to files chosen at random: it cuts a file short, overwrites up to eight bytes, replaces a word with a hostile value such as `NaN`, `-1` or `18446744073709551616`, repeats or drops a line, empties the file, or appends up to 63 random bytes. The test fails when a collector panics, and when a sample is not finite, is negative, is a percentage above 100, or does not carry the time of its round. The percentages of the `kernel.`, `cgroup.` and `agent.` metrics may go above 100 and are exempt. A second test in the file replaces every file of the fake host with random bytes, once.

This is random mutation testing of the parsers. It is not coverage-guided fuzzing: a seeded generator picks the damage, nothing measures which code the damage reaches, no corpus is kept, and only the files of that fake host are mutated. The coverage-guided fuzz targets for the parsers are still open. The [roadmap](docs/roadmap.md#m0-honest-data-and-a-versioned-record) lists the nightly hour of coverage-guided fuzzing as not done, and the [gap analysis](docs/gap-analysis.md#testing-and-evaluation) lists the gap as TE-1. This test stands in for them until they exist, and the nightly run does not replace them.

`make test` runs the test with 400 seeds, from seed 0. `SYSORA_ROBUSTNESS_SEEDS` sets the number and `SYSORA_ROBUSTNESS_FIRST_SEED` sets the first seed. A value that is not an unsigned integer is ignored, and the test then uses its default without saying so.

### The nightly run

`.github/workflows/nightly.yml` runs the robustness test in release mode with 150,000 seeds every day, followed by the chaos and snapshot tests of `sysora-lab`, and on demand from the Actions tab with a seed count and a first seed that you choose. It never runs on a pull request, it can only read the repository (`contents: read`), it keeps no credentials after the checkout and it uses no secrets. The step that reads the two numbers accepts only an integer from 1 to 999999999 for the count and from 0 to 9999999999999999 for the first seed, so that a typo is an error and not a silent run of the defaults.

Unless you give a first seed, the nightly run starts at the number of days since 1970-01-01 times the number of seeds. Each night then takes a new range of seeds, and two nights overlap only if the count changes between them. That explores new damage from night to night, with the same kinds of mutation. It is still seeded random mutation, and it is not the coverage-guided fuzzing that the roadmap asks for.

The default count is sized to take about 30 minutes on a 2-core runner. That is an estimate and not a measurement of a runner. In release mode on a development machine, 150,000 seeds took 661 seconds, and the runner is assumed to be 2.5 times slower, which makes about 28 minutes. More than four fifths of that time was system time, so the disk and the file system of the runner will matter. Eight scheduled runs on GitHub, from 2026-12-16 to 2026-12-22, show that it takes longer: seven passed in 34 to 50 minutes, and the run of 2026-12-19 reached the limit of 60 minutes that the job had then and was cancelled in the test step. The annotation of that job says it exceeded the maximum execution time. The limit is now 90 minutes. The build and the test are one step of the job, so the time of the build alone is not known. Look at the times of the next runs before you raise the seed count.

### Running the Lab

`sysora-lab` injects faults, and it only ever touches what it starts itself. Run it only on a machine that you own and that is not a server. It needs no root. It refuses to start without `--disposable` and a marker file that you made on the host with `sysora-lab mark`, and it refuses a host with running containers, many services, public listeners, a high load or little memory unless you accept the rule with `--accept RULE=REASON`, and the reason is written in the manifest of the run. Check the checkout with `sysora-lab validate --bench bench`, see what the host supports with `sysora-lab catalog --bench bench`, and read [the Bench](docs/bench.md) before a campaign. Do not start a campaign while other builds run: the load of the machine goes into the manifest and marks the run unreliable. Everything a run starts is stopped when it ends or is interrupted, and `sysora-lab clean` removes what a kill left.

### Reproducing a failing seed

A failure names the seed and the round: `a collector panicked: seed 1234, round 1` for a panic, and `seed 1234, round 1: <metric> <labels> = <value>` for an impossible value. The seed fixes the damage. The generator starts from the seed times 31 plus the round, with wrapping arithmetic, and the fake host is written by the same code, so the same code meets the same files. A test checks that a seed makes the same damage every time, large seeds included.

The test stops at the first failure of its range, so the seed that it names is the lowest one that fails in that range. Run that seed alone:

```console
$ SYSORA_ROBUSTNESS_FIRST_SEED=1234 SYSORA_ROBUSTNESS_SEEDS=1 cargo test --release --locked -p sysora-collectors --test robustness
```

Use release mode, as the nightly run does. A debug build checks arithmetic overflow, so a failure can differ between the two profiles. After a fix, add a regression test with a `FakeHost` that holds the damaged file, and run the whole range again, because the next failing seed only shows when the first one passes.

### Rules that the tooling enforces

- **No unsafe code.** The workspace sets `unsafe_code = "forbid"`.
- **No `unwrap`, `expect` or `panic!` outside tests.** Clippy warns on `unwrap_used`, `expect_used`, `panic`, `todo`, `unimplemented` and `dbg_macro`, and `make lint` turns warnings into errors. `clippy.toml` allows them in tests. Return a typed error instead.
- **No printing.** `print_stdout` and `print_stderr` warn. The command line writes through the handles it is given, and the agent logs with `tracing`.
- **Clippy `all` and `pedantic`** are on, with a few pedantic lints switched off in the workspace `Cargo.toml`. Public types implement `Debug`, because `missing_debug_implementations` warns.
- **Formatting** follows `rustfmt.toml`: a maximum width of 100 columns. `.editorconfig` sets the rest.
- **Documentation builds without warnings.** `make doc` fails on a broken link in a doc comment or a README.
- **README doctests.** Every crate's `lib.rs` starts with `#![doc = include_str!("../README.md")]`, so each `rust` block in a crate README is compiled and run by `make test`. A README example has to work. Mark a block `rust,ignore` only when it cannot run.
- **Dependencies** are checked by `cargo-deny` against the licenses and sources in `deny.toml`. Add a dependency only when it earns its place, and record why in the commit message.

### Rules that review enforces

No lint checks these, so a reviewer will.

- **No comments in code.** Names and types say what the code does. A reason belongs in the commit message, in the README of the crate or in an ADR. The same applies to the Python code, where `ruff` also flags commented-out code.
- **Library-grade structure.** Each crate has a README that explains it, with an example that runs. Public items are small and typed. Errors are enums with `thiserror`.
- **Tests build fake directory trees** with `HostPaths::under`, as `FakeHost` in `crates/collectors/src/testing.rs` does, so that they give the same result on any host. Do not make a test depend on the machine's own `/proc`.
- **Configuration is strict.** A new key has a default, a validation rule when it can be wrong, and an entry in [docs/configuration.md](docs/configuration.md). Unknown keys stay errors ([ADR 0009](docs/adr/0009-toml-configuration.md)).
- **The agent only reads.** A change that writes outside the status file, the sinks and the logs, or that opens a network connection or a socket to another process, needs an ADR first ([ADR 0008](docs/adr/0008-cloud-native-agent-contract.md), [ADR 0017](docs/adr/0017-container-names-from-the-runtime-socket.md)).

### Adding a collector

A collector reads kernel files and returns samples. The 13 existing ones are in `crates/collectors/src`, and `load.rs` is the smallest example.

1. **Declare the metrics** in the `define_metrics!` list in `crates/collectors/src/metric.rs`: a constant, a name, a kind and a unit. The tests in that file require unique names in dotted lower snake case, a unit that matches the suffix (`_bytes`, `_percent`, `_seconds`, `_per_second`, `_bytes_per_second`), and `_total` on counters only.
2. **Write the collector** in a new file. Implement `Collector`: `name` returns the collector name, and `collect` builds the samples of one round. Read every file through `context.paths` (`proc_path`, `sys_path`), never through an absolute path, so that a container and a test can redirect it. Use `SampleBuffer` to build the samples with the timestamp of the round, and `RateTracker` to turn a counter into a rate. A rate has no value on the first round. A missing file becomes a `CollectError`, and a collector that has never worked is then reported as `unavailable` and not as a failure.
3. **Register it** in `crates/collectors/src/settings.rs`: add a `CollectorKind` variant, put it in `ALL` (whose length changes) and `as_str`, and add it to the `match` in `CollectorsSettings::collector`. The tests there assert the number of collectors, so update them. Add the `mod` and the `pub use` to `lib.rs`. If it needs limits, add a settings struct with `#[serde(default, deny_unknown_fields)]` as a field of `CollectorsSettings`, which the agent configuration embeds.
4. **Test it** with a `FakeHost` that holds the files, covering a normal read, a missing file and a malformed one. Extend `crates/collectors/tests/full_host.rs` when the collector is part of a complete host.
5. **Document it:** the collector table in `crates/collectors/README.md`, the sources table and the keys in [docs/configuration.md](docs/configuration.md#collectors), the metric table in [docs/observability.md](docs/observability.md#what-the-v01-agent-collects), and an entry in [CHANGELOG.md](CHANGELOG.md).

### Adding a default rule

The default rules are Rust functions in `crates/observers/src/defaults.rs`, grouped by domain: `memory_rules`, `cpu_rules`, `storage_rules`, `network_rules`, `kernel_rules`, `container_rules` and `agent_rules` for threshold rules, then `default_forecast_rules` and `default_anomaly_rules`.

1. **Add the rule** with the builder that the neighbouring rules use: an id of the form `<domain>.<name>`, a one-line description, the metric, the domain, and the limits with `.warn()` and `.crit()`. Add `.labeled(key, value)` to select one series, `.on_delta()` for a counter, and `.sustain(raise, clear)` when 3 and 3 rounds do not fit.
2. **Watch a metric that exists.** `crates/agent/tests/catalog.rs` fails when a default rule watches a metric that no collector and no agent vital produces (`every_default_rule_watches_a_metric_the_agent_produces`). The same file checks that collector and agent metric names never collide, and that the default configuration builds a pipeline. A rule for a metric that does not exist yet needs its collector first.
3. **Keep the rule set valid.** The tests in `defaults.rs` require every rule to validate, ids to be unique across the threshold, forecast and anomaly sets, and every forecast window to fit the default series capacity.
4. **Document it** in the default rule tables of [docs/configuration.md](docs/configuration.md#default-rules) by hand, and update the rule count where it appears: `README.md`, `docs/architecture.md`, `docs/roadmap.md` and `docs/configuration.md`.

A new kind of detector, rather than a new rule, is an `Observer`. [docs/observers.md](docs/observers.md#adding-a-detector) shows how.

### Releasing

A release is a version pull request, a tag and a workflow run. The steps, the checks after each one and what cannot be undone are in [docs/releasing.md](docs/releasing.md). Pushing a tag that starts with `v` starts the `release` workflow, and a version published to npm can never be reused, so tag only from a `main` whose CI is green.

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

- Be honest about status. Anything not implemented is described as a proposal, and marked Conceptual.
- Present numbers as **targets**, never as results, until measured by a real benchmark.
- Mark external facts that need checking (licenses, name availability, model revisions) as *verify*.
- Do not describe a derived model as pretrained from scratch.
- Record significant decisions as ADRs instead of editing history.
- Every command, flag, key and default in the documentation comes from the code. Configuration and command blocks have no comments in them. Explain in the text instead.
- A TOML block that is presented as working has to parse and pass `sysora config check`. Mark a block that shows a design which does not exist with `toml conceptual`.
- Keep the changelog in [CHANGELOG.md](CHANGELOG.md) up to date: one bullet under Unreleased for each capability you add.

## Architecture Decision Records

Copy [docs/adr/template.md](docs/adr/template.md), number it sequentially, and add it to the ADR index. Do not edit an accepted ADR to change its decision; supersede it with a new one.

## Conduct

Everyone who takes part follows the [code of conduct](CODE_OF_CONDUCT.md).

## License

Sysora is licensed under [Apache-2.0](LICENSE). Unless you state otherwise, any contribution you submit is licensed under the same terms (section 5 of the license). Record the license of any third-party model, dataset or dependency you add; for models see [docs/third-party-models.md](docs/third-party-models.md).

## Safety

Do not add code or documentation that normalizes privileged actions, package publishing or external data upload without explicit authorization. Fault injection belongs only in the isolated lab, never in production. To report a vulnerability, follow [SECURITY.md](SECURITY.md) and do not open a public issue.
