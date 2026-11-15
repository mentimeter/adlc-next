# Pull request gate

Run the trusted base version of the binary, not one built from the change:

```sh
adlc-next verify --base origin/main --head HEAD --pr 1 --repo example/project
```

The job needs the base and head history. It needs `GITHUB_TOKEN` with `contents: read`
and `pull-requests: write`. `GITHUB_API_URL` defaults to `https://api.github.com`;
HTTP is accepted only on loopback for offline tests.

The gate reads `.adlc/config.json` from `--base`. Its `policy` can name another
repository-relative JSON file on that same base. No personal settings or head
settings are loaded. `gate.mode` precedence is organisation policy, repository
config, `--mode`, then `warn`. Invalid base settings refuse verification.

Modes are `off`, `warn` and `enforce`. Off prints one line and makes no API calls.
Warn always reports but exits zero. Enforce exits one for failed checks. A refusal
to read the trusted policy exits one in either reporting mode. Usage errors exit two.
Refusals post no comment: the mode is unknown and may be off. A failed comment
request never changes the verdict or exit code. The report ends with the scrubbed
comment error, whether enforce passes or fails or warn reports a warning.

`--remote` defaults to `origin`. Certificate fetches accept GitHub HTTPS remotes
(also the `git@github.com:` spelling). Initial ref and remote discovery reads
clone-local config with risky execution settings overridden. It disables
user/system config and environment overrides and passes the canonical clone top
as `safe.directory`. Subsequent object reads and fetches run in a disposable bare
view with no clone-local config or helpers. Git is resolved from absolute PATH
entries outside the repository; install git or put it on PATH if none is found.
A clone without that remote can use a local
`refs/adlc/cert/<ticket>` ref, which keeps tests offline. Missing objects fail closed.

The status comment uses a hidden marker and the authenticated author. The next run
edits the last matching comment. When GitHub denies `/user` with HTTP 403, the gate
prefers the last marker comment from exactly `github-actions[bot]` with type `Bot`.
Otherwise it edits the last marker comment whose author has type `Bot` and a login
ending in `[bot]`. It creates a comment if none matches or that edit fails.
It never uses that fallback to edit a human's comment, even if the login looks
like a bot's. The check status is the
signal, not the comment: any workflow with the job token can edit the comment.
Every output and comment passes through `Secret::scrub`.

The gate makes no model calls and runs no check command from the change. It reads
git objects only. Code-state checks use the last statement for each step;
signature and identity checks cover every statement. Frozen tests come from the
last `test-first` subject commit; later edits, including edits restored before
head, fail. Frozen-file checks compare modes and object ids in one batched
`git diff-tree --stdin` call over the ancestry-path commits. Raw NUL-delimited
paths are filtered in Rust against the frozen set, without passing that set in
argv. A child path under a frozen file replaced by a directory counts as a change
to that frozen file. Unrelated paths are ignored.

For a subject that still exists in head's ancestry, the recorded tree and patch id
must match; a subject in base history fails, except for plan approval. Only if the
subject is missing or no longer an ancestor does the gate search
`rev-list --reverse --topo-order head ^base` for the first commit with the recorded
stable patch id. If the old subject still resolves, the candidate must also match
its whitespace-exact `git patch-id --verbatim`. Each diff uses that commit's own
merge base with base. The search takes the first candidate satisfying both checks.
This rule applies to every step. A pruned subject is bound only by the
whitespace-insensitive patch id: accepting a whitespace-only rewrite in that case
is a known limit. No recorded patch id or no match gives `Wrong subject`. Frozen
checks start at the equivalent `test-first` commit. Hand-resolved conflicts are
outside this rule.

Both patch-id modes share the finite exact run-data name set in [contract 9.2](../../docs/contract.md#92-a-statement); reviewer answers cover rounds 1 through 255, the `u8` counter's range that an owner's granted rounds can reach. Unlisted names count. A head symlink with an `.adlc` component in its own path or target turns exclusions off.
A gitlink anywhere in the head tree also turns exclusions off. A gitlink removed
by the change does not: only the head tree decides.

`git patch-id --verbatim` requires git 2.39 or later. If it fails, verification
fails closed. Upgrade git to 2.39 or later, then retry verify.

The CI-only statement-removal
store in contract 9.5 is reported as `not-checked`. Inline threads, fork pull
requests and other hosts are outside this version.

`verify --chain` remains the separate local chain-verification command.
