# sysora-code

Read-only access to source repositories, text and syntax search, discovery of an unfamiliar repository and confined patches. Nothing in this crate runs code from a repository: there is no Git hook, filter or external program, and no network.

- `RelativePath` is a path that cannot leave the directory it is joined to. It rejects absolute paths, `.` and `..`, empty components, NUL bytes, control and invisible characters, backslashes and every spelling of `.git` that a case folding or normalizing filesystem would treat as the same name.
- `WorkspaceRoot` is a directory opened once and used through file descriptors. Every operation walks the path one component at a time without following symbolic links, so a link that appears under the root, even while a write is running, is refused and never followed.
