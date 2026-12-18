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
