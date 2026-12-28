# 0059. Isolated workspaces, and what "verified" means for a patch

- **Status:** Accepted
- **Date:** 2026-12-22
- **Deciders:** Project maintainers

## Context

The Coder proposes changes to source code that it did not write, for a repository that may be hostile, using a model that can be wrong or manipulated. Two things have to hold. The repository that production uses must never be changed by the Coder. And the word "verified" must mean something that a model cannot produce by saying it: a patch is trusted exactly as far as tests that the model did not write, run in a sandbox, agree.

Constraints:

- The sandbox of [ADR 0047](0047-tiered-sandbox-without-unsafe-code.md) runs commands in a workspace directory. The tests of a repository can write anywhere in their tree, spawn processes and read files, and some are flaky.
- Many repositories have no failing test for the defect. Without one, nothing shows that a patch fixes anything.
- The host is small, so copies must be bounded and removed.

## Decision

1. **The original is read and never written.** A Git repository is read from its object store by `sysora-code` at `HEAD` or at `--rev`, so only committed files are copied, and a plain directory is read through a confined root that does not follow links. The report records `integrity.base_unchanged` and, for a plain directory, `source_unchanged` from a hash of the tree before and after.
2. **A workspace holds two copies**: a pristine base copy and a working copy. Its root must neither hold nor lie inside the repository. A copy drops links that lead outside the tree and special files and counts them, refuses a tree over the limits of files and bytes, does not follow submodules, and shares no inode with the original, so a hard link cannot be written through.
3. **Every test run uses its own fresh copy** of the working copy, made at that moment and removed when the run ends. Runs are disjoint, so a test that writes into its tree cannot affect another run or the edits.
4. **Tests run in the sandbox at a tier the operator names at least** (`namespace` by default) and never in a weaker one. If the base cannot be run, the job ends as `not_verifiable` before any model call, and a command that could not start is `not_runnable` and never counts as a failing test.
5. **The base is measured before the model is asked.** The chosen command runs several times (3 by default) with a seed per repetition and a time budget, and each test is `passing`, `failing`, `flaky` or `skipped`. The patched tree gets the same number of runs and seeds, and a measurement with a different count cannot be compared.
6. **Verified** means all of: the patch applies cleanly to a fresh copy of the base; at least one test failed on every run of the original and passes on every run with the patch, or, when nothing failed before, a test that the patch adds fails on the original and passes with it; no test regressed, became flaky, was skipped, was removed or newly fails; the review found nothing that blocks; and the answer cites the current `diff:` reference. A test that passes only some of the runs is never a fix. A test that disappeared is a regression, because deleting a failing test would otherwise fix everything.
7. **Without evidence the result is `unverified`**, whatever the model says. A patch for a repository whose tests all pass on the original, with no test added that fails there, is reported as a candidate and never as verified.
8. **The output is a patch and a report**, and applying the patch anywhere is an action that a person takes.

## Alternatives considered

- **Run the tests in the original directory and restore it afterwards.** Cheaper, but one missed write or one crash changes the original, and "restore" is itself code that has to be trusted.
- **An overlay or snapshot file system.** Needs privileges or kernel features that many hosts do not give, and the copy is small for the repositories this targets.
- **Trust the model's statement or the last test run.** One passing run does not separate a fix from a flaky test or from a deleted one, and the model's statement is data.
- **A second model as the judge.** It would share the failure modes of the first, and the tests are a better oracle where they exist.
- **Count a patch with a plausible look as verified when no test fails.** It would make the label meaningless exactly where a person needs it most. The conservative label costs some correct patches a "verified", which the evaluation counts separately.

## Consequences

- **Positive:** the original cannot be changed by this code path, which tests check with file hashes taken outside the code under test, including hostile test processes and links. A verified patch comes with named tests as proof. A broken or missing test setup is reported as such instead of as a result.
- **Negative:** a repository with no failing test for the defect yields `unverified` patches only, and the model must add a reproducing test to reach `verified`. Three repetitions cost three times the test time on the base and again on every patched check, bounded by the budget. A copy of a large tree is slow and costs disk, bounded by the limits. Uncommitted changes in a Git work tree are not part of the copy.
- **Follow-ups:** a `microvm` tier for code that must be treated as hostile native code, a cache of the measurement of an unchanged base, copy-on-write copies where the file system has them, and measuring how often tests of real repositories are flaky enough to make `verified` unreachable.
