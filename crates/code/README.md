# sysora-code

Read-only access to source repositories, text and syntax search, discovery of an unfamiliar repository and confined patches. Nothing in this crate runs code from a repository: there is no Git hook, filter or external program, and no network.

## Paths and roots

- `RelativePath` is a path that cannot leave the directory it is joined to. It rejects absolute paths, `.` and `..`, empty components, NUL bytes, control and invisible characters, backslashes and every spelling of `.git` that a case folding or normalizing filesystem would treat as the same name.
- `WorkspaceRoot` is a directory opened once and used through file descriptors. Every operation walks the path one component at a time without following symbolic links, so a link that appears under the root, even while a write is running, is refused and never followed.

## Git reader

`Repository` reads a repository with its own parser: loose objects, pack files (index version 2, offset and reference deltas), `packed-refs`, loose references, the index, linked worktrees and `.git` pointer files, shallow boundaries. It never starts `git`, never reads a hook, a filter or an include, and never follows `objects/info/alternates`.

- Revisions: `HEAD`, `@`, reference names, hexadecimal prefixes, `^`, `^N`, `~N`, `^{commit}`, `^{tree}`, `^{blob}`, `^{tag}`, `^{}` and `<revision>:<path>`. Reflog, range and index syntaxes are refused with a reason.
- History: `log` with a path filter that follows Git's history simplification, `first_parent`, author and time filters, and examined-commit and time budgets that report why a result is partial.
- `diff_commit` and `diff_trees` with exact rename detection, `blame` with exact rename following and budgets, and `status`, which compares HEAD, the index and the working tree by content. Filters and ignore rules are not evaluated and untracked files are not listed.
- Limits live in `GitLimits`. A repository that uses SHA-256 object names, the reftable backend, a split or sparse index or a newer repository format is refused by name.

```no_run
use sysora_code::{LogOptions, Repository};

fn recent(path: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    let repository = Repository::open(path)?;
    let head = repository.resolve_commit("HEAD")?;
    let outcome = repository.log(&head, &LogOptions { max_count: 10, ..LogOptions::default() })?;
    for entry in outcome.entries {
        println!("{} {}", entry.id.short(), entry.summary);
    }
    Ok(())
}
```

## Search

`search_worktree` and `Repository::search_tree` search a directory or a commit tree with a regular expression engine that runs in time linear in the input. Patterns, files, bytes, matches, line length and time are all bounded, binary files are skipped, `.git` is never entered and symbolic links are never followed. The outcome says which bound stopped the search.

## Workspaces and patches

- `Repository::materialize` writes a tree into an empty `WorkspaceRoot`. `.git` is never written, a symbolic link is created only when its target stays inside the workspace and every skipped link and submodule is reported.
- `parse_patch` reads a git-style unified diff strictly: both `a/` and `b/` prefixes, hunk counts that match, only modes 100644 and 100755, no binary patches, no copies, no links or submodules, bounded size, files, hunks and lines. Every path goes through `RelativePath` before it is used, so a traversal, an absolute path, a protected `.git` spelling or an invisible character is refused at parse time.
- `apply_patch` plans every file in memory and writes only if all of them apply. Writes go through `WorkspaceRoot`, never follow a link and replace files instead of writing through hard links. A failure while writing is rolled back. Options select a dry run, a reversal and a bounded line offset (zero by default).
- `generate_patch` and `diff_workspace` write the same format, including renames found as exact content moves, and refuse binary files, oversized files and new links.

```no_run
use sysora_code::{ApplyOptions, PatchLimits, WorkspaceRoot, apply_patch, parse_patch};

fn dry_run(root: &std::path::Path, text: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
    let patch = parse_patch(text, &PatchLimits::default())?;
    let workspace = WorkspaceRoot::open(root)?;
    let options = ApplyOptions { dry_run: true, ..ApplyOptions::default() };
    let report = apply_patch(&patch, &workspace, &options)?;
    println!("{} files would change", report.files.len());
    Ok(())
}
```

## Discovery

`discover_worktree` and `Repository::discover_tree` describe a repository from its structure alone: language shares by file extension, manifests and lock files, test locations by directory and file name, entry points, CI files, and candidate build and test commands. Every command is an argument vector with the manifest it came from and the evidence that produced it; none is run and none is built from a shell string. Manifests that cannot be parsed add nothing instead of failing the call, nested members of a Cargo or npm workspace do not repeat the workspace command, and every list is bounded with `truncated` set when a bound applied. There is no table from application or framework names to diagnoses.

## Syntax (feature `syntax`)

With the `syntax` feature and one `lang-*` feature per grammar (`lang-rust`, `lang-python`, `lang-javascript`, `lang-typescript`, `lang-go`, `lang-java`, `lang-c`, or `all-languages`), `outline` and `outline_path` list definitions with kind, lines, nesting and a one-line signature, `run_query` runs a caller-supplied tree-sitter query, and `symbols_in_worktree` and `Repository::symbols_in_tree` search symbols across a directory or a commit. Without the features nothing is compiled and every call reports `NotCompiled`. Source size, parse time, symbol count, query size, query matches and query time are bounded, broken source still yields an outline and says it had syntax errors, and files above the limit are counted as skipped. The grammars are C code that runs in the calling process, so parsing hostile source inherits their memory-safety exposure; the bounds limit cost, not that risk.
