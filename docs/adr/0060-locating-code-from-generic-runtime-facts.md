# 0060. Locating code from generic runtime facts

- **Status:** Accepted
- **Date:** 2026-12-22
- **Deciders:** Project maintainers

## Context

An incident carries text produced by running software: stack frames, log lines, error messages, configuration keys, paths. The Coder has to turn that into the files of a repository that is worth reading first. The project rule is that nothing in this step is a mapping from an application, a framework or a repository layout to a diagnosis: no table of names, no regular expression written for one product. The step has to work on a repository that nobody at the project has seen.

## Decision

1. **Extract facts from the text without knowing the language.** Paths (with a line number when one follows), identifiers from frame lines, from calls written with a parenthesis and from compound names (snake case, camel case with two humps or more, at least four bytes) that occur in a line that looks like an error or a frame, messages in quotes or after an error marker, keys that look like configuration, and shell commands. Plain words in prose are not identifiers. Every list has a limit and the extraction says when it stopped.
2. **Check every fact against the repository** and rank files by signals that mention no application: a path that exists in the tree (the strongest, matched by its longest common suffix), a symbol defined once or in a few files (a name defined in more than a handful of files is too generic and is ignored), a message or a configuration key that occurs in a few files, a frame line, and a recent change. A signal has a strength and a per-kind cap, so no single kind decides. A hit in a test file weighs less than a hit in source, a candidate under a minimum score is dropped, and ties are cut.
3. **Use history as evidence.** The commits that touched a candidate in a window before the onset, and the blame of the lines named by a frame, are attached to the candidate and add a bounded signal. The model can ask for the blame itself with `code.blame`.
4. **Say how sure.** The location is `found` or `not_found` with a reason, each candidate has a strength and the list of its signals, and the report carries all of it, so a reader can see why a file ranks where it does.
5. **No semantic claims.** Descriptive text with no error line, frame, path or quoted message produces no candidate. The model still has `code.search` and `code.symbols`, and the case is reported honestly.
6. **Property tests, not name tests.** A test renames every identifier in the repository and in the evidence and checks that the ranking is the same, and others check that a generic name is ignored and that a path in a deeper directory beats a file of the same name elsewhere.

## Alternatives considered

- **A table from application names to repositories or directories.** Forbidden by the project rule, and brittle: it knows only what its author saw.
- **Embeddings of the repository.** A real option, but it needs a model and an index, and the question of whether it beats keyword and symbol search belongs to an experiment, which this step makes possible by being the baseline.
- **Asking the model to name the files.** It would put an unchecked guess where a verifiable fact is available, and it would cost tokens for every incident.
- **A learned ranker.** Not before there are verified trajectories to train it, and it has to beat this baseline on held-out incidents to ship.
- **Reading executable paths, build identifiers, container labels and package metadata.** Right for the host side, and out of scope here: the Coder is given a repository, and the link from a running process to a repository is not built.

## Consequences

- **Positive:** the same code works on a Rust, a Python and a JavaScript repository, and the signals are inspectable. The baseline for a learned ranker exists, and the evaluation scores it against two naive ones.
- **Negative:** text with no technical marker finds nothing. A compound-name rule that was added after the first generated tasks failed on one of them is development data and not evidence that it generalizes. A name that is common in one repository and rare in another is handled only by the many-files rule.
- **Follow-ups:** run the localization of E13 on repositories that the authors did not write, measure `hit@k` against recent-change and random baselines on real incidents, add the runtime-to-repository links of the design (build identifiers, labels, deployment history), and compare with an embedding ranker.
