# Pull request gate

This crate is the pull request gate. It runs as `adlc-next verify` in CI. It checks that a pull request carries a
valid certificate for its change.

The exact rules are in [contract §10](../../docs/contract.md#10-the-pull-request-gate).

## Run it

Run the trusted base version of the binary. Do not build the binary from the change.

```sh
adlc-next verify --base origin/main --head HEAD --pr 1 --repo example/project
```

| Option | Meaning |
|---|---|
| `--base` | The trusted base ref. The gate reads its settings from here. |
| `--head` | The head of the pull request. |
| `--pr` | The pull request number. |
| `--repo` | The repository, as `owner/name`. |
| `--mode` | `off`, `warn` or `enforce`. See [Modes and exit codes](#modes-and-exit-codes). |
| `--remote` | The remote for certificate fetches. The default is `origin`. |

The CI job needs:

- the history of both the base and the head.
- `GITHUB_TOKEN` with `contents: read`, `pull-requests: write`, `checks: read` and `statuses: read`. The gate reads
  checks only when CI runs the broad tests ([contract §10](../../docs/contract.md#broad-tests-in-ci-at-the-gate)).
- `GITHUB_API_URL` only for another host. The default is `https://api.github.com`.

The gate accepts HTTP only on loopback. Offline tests use this.

`verify --chain` is a separate command for local chain checks. See
[contract §7.3](../../docs/contract.md#verify---chain).

## Modes and exit codes

| Mode | What the gate does | Exit code |
|---|---|---|
| `off` | Prints one line. Makes no API calls. | 0 |
| `warn` | Always reports. | 0 |
| `enforce` | Reports. Fails when a check fails. | 1 for a failed check |

- The mode comes from the first of these that sets it: organisation policy, repository config, `--mode`, then `warn`.
- A refusal to read the trusted policy exits 1, in `warn` and in `enforce`.
- A usage error exits 2.
- A refusal posts no comment. The mode is unknown at that point, and it may be `off`.
- A failed comment request never changes the verdict or the exit code.
- The report ends with the scrubbed comment error. This holds for a pass, a failure and a warning.

## Settings

- The gate reads `.adlc/config.json` from `--base`.
- Its `policy` key can name another repository-relative JSON file on the same base.
- The gate loads no personal settings and no settings from the head.
- Invalid base settings refuse verification.

See [Finding the policy](../../docs/contract.md#finding-the-policy) in the contract.

## What the gate trusts

- The gate makes no model calls.
- It runs no check command from the change. It reads git objects only.
- Code-state checks use the last statement for each step.
- Signature and identity checks cover every statement.

### Git access

- Certificate fetches accept GitHub HTTPS remotes. The `git@github.com:` form also works.
- The first ref and remote lookup reads clone-local config. It overrides risky execution settings.
- That lookup disables user config, system config and environment overrides. It passes the canonical clone top as
  `safe.directory`.
- Later object reads and fetches run in a disposable bare view. That view has no clone-local config and no helpers.
- Git comes from an absolute PATH entry outside the repository. If none is found, install git or put it on PATH.
- A clone without the remote can use a local `refs/adlc/cert/<ticket>` ref. Tests use this to stay offline.
- Missing objects fail closed.

The rules for a trusted git program are in
[Trusted programs](../../docs/contract.md#trusted-programs).

### Tests changed after test-first

- The tests of `test-first` come from the last `test-first` subject commit.
- A later change to one of them never fails the gate. The status comment names each changed test in the line
  `Tests changed after test-first: …`, so a person reviews it with the change.
- A test that the run added or edited at `test-first` and that only grew at mutation is not named.
- For a retroactive run, the status comment also names each test at the recorded head that a later commit changed, with
  its blob id at the recorded head. A recorded removal that the `tests` reviewer confirmed is listed as a removed
  branch test. A removal without the record or the confirmation fails the gate.
- `test-first` must still change a test. Without one, the gate reports `No changed test at test-first`.
- Rust code filters the raw NUL-delimited paths against the tests of `test-first`. The set is not passed in argv.

### Finding the subject commit

This rule applies to every step.

1. The subject can still exist in the head's ancestry. Then its recorded tree and patch id must match.
2. A subject in the base history fails. Plan approval is the exception.
3. The subject can be missing or no longer an ancestor. Then the gate searches
   `rev-list --reverse --topo-order head ^base`. It looks for the first commit with the recorded patch id.

- The patch id is whitespace-exact (`git patch-id --verbatim`). So a whitespace-only rewrite does not match, also
  when the old objects are pruned.
- Each diff uses the merge base of that commit with the base.
- The search takes the first candidate that passes the checks.
- No recorded patch id, or no match, gives `Wrong subject`.
- The test checks start at the equivalent `test-first` commit.
- Hand-resolved conflicts are outside this rule.

The patch id leaves out run data. The exact names, and the symlink and gitlink rules, are in
[Subject and patch id](../../docs/contract.md#subject-and-patch-id).

`git patch-id --verbatim` requires git 2.39 or later. The gate runs it first for the head. If it fails, verification
fails closed. Upgrade git to 2.39 or later, then retry verify.

## The status comment

- The comment carries a hidden marker and the authenticated author.
- The next run edits the last matching comment.
- GitHub can deny `/user` to a job or App token with HTTP 403. Then the gate picks a comment in this order:
  1. The last marker comment from exactly `github-actions[bot]`, with type `Bot`.
  2. The last marker comment whose author has type `Bot` and a login that ends in `[bot]`.
- With a known author, the gate edits the newest matching comment, or creates one when none matches. A failed edit
  is an error.
- In the fallback, the gate skips only HTTP 403 and 404 edit errors. It creates a comment only when it cannot edit
  any match.
- The fallback never edits a human's comment, even when the login looks like a bot's.
- A rate limit is not a token problem. A 403 or 429 whose JSON `message` names a rate limit is an error, for `/user`
  and for an edit. The error says to wait for the limit to reset.
- Every output and comment passes through `Secret::scrub`.

The check status is the verdict, not the comment. Any workflow with the job token can edit the comment.

## Not built yet

- The CI-only store against removed statements, in [contract §9.5](../../docs/contract.md#95-protection). The gate
  reports it as `not-checked`.
- Inline threads.
- Pull requests from a fork.
- Hosts other than GitHub.

## Tests

```sh
cargo test -p adlc-gate
```

| File | Covers |
|---|---|
| [`tests/it/gate.rs`](tests/it/gate.rs) | Modes, settings, comments, subjects, run data and chain checks |
| [`tests/it/test_first_tests.rs`](tests/it/test_first_tests.rs) | Which tests `test-first` changed |
| [`tests/it/retroactive.rs`](tests/it/retroactive.rs) | Retroactive runs |
