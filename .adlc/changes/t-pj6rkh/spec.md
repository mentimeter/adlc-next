# Read each repository's git in the dashboard when it starts outside a clone

## Intent

The OpenChamber extension starts the dashboard in the home folder, which is not inside a git clone. There, every git read of the dashboard fails. The Repository tab then loses its origin values without a word, and its preview blames a missing local ref. This change makes these reads work, and makes a failed read show its real reason and next action.

## Done when

1. Start the dashboard server for another program in a folder outside every clone. Ask for a registered repository that has an origin default branch. Its preview is accepted and names that branch as its base. Its Repository tab shows the values from that branch.
2. When the Repository tab or its preview cannot read the base, it names the real reason and its next action. A failed git read shows the git error. A clone without any origin ref keeps today's fetch line.
3. A dashboard started inside a clone keeps today's preview and Repository tab for its repository.
4. A git read from the library code still refuses to run when the working folder is outside every clone.
5. The command line still refuses a mutation-testing run that starts outside every clone.

## Behavior choices

- A dashboard started outside every clone reads each registered repository from that repository's checkout. Git programs on PATH inside that checkout stay skipped.
- A dashboard started inside a clone keeps today's lookup, so git programs inside that clone also stay skipped.
- Origin with both main and master but no HEAD ref is a base that cannot be read. The line names this case and tells the owner to set origin's HEAD ref (added by the planning agent).
- The stats page reads git the same way. It still leaves out a repository whose reads fail, without a line.

## Out of scope

- The OpenChamber extension keeps starting the dashboard in the first registered checkout. The pull request names the follow-up: start it in the home folder again.
- Dashboard reads that already run git with the shared git folder, such as the worktree list and the GitHub name of origin.
- The command-line rule that refuses git reads from a folder outside every clone.

## Outside states

- git — dashboard started outside every clone, repository has an origin default branch: the preview and the tab use that branch. Test: `crates/adlc-next/tests/dashboard/dashboard_web.rs`
- git — dashboard started inside a clone: the lookup is unchanged. Test: `crates/adlc-next/tests/dashboard/dashboard_web.rs`
- git — the trusted git lookup or the read fails: the preview and the tab show the git error and its next action. Test: `crates/adlc/src/dashboard/tests.rs`
- git — origin has main and master but no HEAD ref: the preview and the tab name the case and the set-head action. Test: `crates/adlc/src/dashboard/tests.rs`
- git — no origin default branch ref: the preview keeps today's fetch line, and the tab reads the checkout's file. Test: `crates/adlc/src/dashboard/tests.rs`

---

## Appendix

### Links

- [`crates/adlc/src/dashboard/repo_settings.rs`](https://github.com/mentimeter/adlc-next/blob/1bdc3f14de3decb006f31c6eb1aee0a6c47044db/crates/adlc/src/dashboard/repo_settings.rs#L1330-L1356): read. `origin_config` maps every `default_base` error and `Ambiguous` to no base.
- [`crates/adlc/src/dashboard/repo_settings.rs`](https://github.com/mentimeter/adlc-next/blob/1bdc3f14de3decb006f31c6eb1aee0a6c47044db/crates/adlc/src/dashboard/repo_settings.rs#L1786-L1790): read. `preview` pushes the "no local ref" problem for any missing base.
- [`crates/adlc-base/src/program.rs`](https://github.com/mentimeter/adlc-next/blob/1bdc3f14de3decb006f31c6eb1aee0a6c47044db/crates/adlc-base/src/program.rs#L487-L546): read. `with_working_directory` sets the lookup folder per thread; `trusted_program_on_path` refuses a lookup folder outside every clone.
- [`crates/adlc/src/feedback.rs`](https://github.com/mentimeter/adlc-next/blob/1bdc3f14de3decb006f31c6eb1aee0a6c47044db/crates/adlc/src/feedback.rs#L495-L498): read. Feedback already wraps its reads in `with_working_directory`.
- [`crates/adlc-evidence/src/git.rs`](https://github.com/mentimeter/adlc-next/blob/1bdc3f14de3decb006f31c6eb1aee0a6c47044db/crates/adlc-evidence/src/git.rs#L240-L272): read. `DefaultBase` and `SET_HEAD`.
- [`crates/adlc-next/tests/dashboard/dashboard_web.rs`](https://github.com/mentimeter/adlc-next/blob/1bdc3f14de3decb006f31c6eb1aee0a6c47044db/crates/adlc-next/tests/dashboard/dashboard_web.rs#L2033-L2064): read. The pattern for a server started outside a clone, with a registered repository list.

### Changes

- [`crates/adlc/src/dashboard/web.rs`](https://github.com/mentimeter/adlc-next/blob/1bdc3f14de3decb006f31c6eb1aee0a6c47044db/crates/adlc/src/dashboard/web.rs#L1215-L1272): the `/api/settings/repository` and preview handlers run `repo_settings::view` and `preview` through one small helper. When the server's folder is outside every clone, the helper calls `adlc_base::program::with_working_directory(&top, ..)`; else it runs the closure as today. Checks 1 and 3.
- [`crates/adlc/src/dashboard/web.rs`](https://github.com/mentimeter/adlc-next/blob/1bdc3f14de3decb006f31c6eb1aee0a6c47044db/crates/adlc/src/dashboard/web.rs#L893-L920): `stats_reply` runs the `user.email` read and each repository's `stats::compute` reads through the same helper, per repository. No check: it uses the helper that Check 1 covers, and the stats fixture needs committed run records.
- [`crates/adlc/src/dashboard/repo_settings.rs`](https://github.com/mentimeter/adlc-next/blob/1bdc3f14de3decb006f31c6eb1aee0a6c47044db/crates/adlc/src/dashboard/repo_settings.rs#L1330-L1418): `origin_config` also returns a problem line: the error message plus its next action, or the `Ambiguous` line with `SET_HEAD`. `Missing` gives none. `view` passes that line as its `problem` when it falls back to the checkout. Check 2.
- [`crates/adlc/src/dashboard/repo_settings.rs`](https://github.com/mentimeter/adlc-next/blob/1bdc3f14de3decb006f31c6eb1aee0a6c47044db/crates/adlc/src/dashboard/repo_settings.rs#L1786-L1790): `preview` pushes that line, and keeps the fetch line only for `Missing`. Check 2.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/1bdc3f14de3decb006f31c6eb1aee0a6c47044db/docs/contract.md?plain=1#L13748-L13754): the dashboard server reads a registered repository's git from its checkout when it starts outside every clone. [Repository changes](https://github.com/mentimeter/adlc-next/blob/1bdc3f14de3decb006f31c6eb1aee0a6c47044db/docs/contract.md?plain=1#L35558-L35560): a base that cannot be read gives its reason as a problem. No check: docs.

### Implementation choices

- The helper decides "outside every clone" once, at server start, from the server's folder. A failed `crate::git::discover` of that folder counts as outside.
- `adlc-base` and `adlc-evidence` do not change, so the command-line rule and its tests stay as they are.
- The new test in `dashboard_web.rs` starts `--serve --port 0` with piped stdin, as `the_web_dashboard_serves_another_program` does. It sets `ADLC_NEXT_REPOS` and a folder outside every clone, as the feedback test does. It is the one new end-to-end test: the request asks for serve mode, and only a real process has the outside working folder.
- The unit test in `tests.rs` is one table over the base states: a folder that is not a clone, main and master without HEAD, and no origin ref. It calls `repo_settings::preview` and `view` directly.

### Test plan

Test: `crates/adlc-next/tests/dashboard/dashboard_web.rs`
Test: `crates/adlc/src/dashboard/tests.rs`

- Unchanged: the command-line rule for a folder outside every clone does not change.
  - `crates/adlc-evidence/tests/it/git_program.rs`
  - `crates/adlc-next/tests/cli/cli.rs`
- Unchanged: these Repository tab tests start inside a clone with an origin ref, so the lookup and the lines stay the same.
  - `crates/adlc-next/tests/dashboard/dashboard_web.rs`
  - `crates/adlc/src/dashboard/repo_settings.rs`
- Unchanged: it only lists the test modules of the target.
  - `crates/adlc-next/tests/dashboard/main.rs`

### Checks

Check 1: `cargo nextest run --offline -p adlc-next --test dashboard repository_settings_read_origin_when_the_server_starts_outside_a_clone`
Check 2: `cargo nextest run --offline -p adlc dashboard::tests::repository_base_problems_name_the_real_reason`
Check 3: `cargo nextest run --offline -p adlc-next --test dashboard repository_changes_preview_against_origin`
Check 4: `cargo nextest run --offline -p adlc-evidence reads_refuse_outside_a_clone`
Check 5: `cargo nextest run --offline -p adlc-next --test cli conformance_mutate_switched_outside_a_clone_refuses_at_once`
