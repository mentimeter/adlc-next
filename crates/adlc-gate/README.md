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
edits that comment. GitHub Actions job tokens use `github-actions[bot]` when GitHub
denies their `/user` lookup. Every output and comment passes through `Secret::scrub`.

The gate makes no model calls and runs no check command from the change. It reads
git objects only. Code-state checks use the last statement for each step;
signature and identity checks cover every statement. Frozen tests come from the
last `test-first` subject commit; later edits, including edits restored before
head, fail. The CI-only statement-removal
store in contract 9.5 is reported as `not-checked`. Inline threads, fork pull
requests and other hosts are outside this version.

`verify --chain` remains the separate local chain-verification command.
