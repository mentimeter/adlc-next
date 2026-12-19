# Add --yes to adlc-next update and shorten the stale-core notice

## Intent

When the core is behind the run's base, `start` says so and suggests `adlc-next update main`. On a terminal, that command waits for a yes-or-no answer. A new `--yes` flag skips every question. The notice suggests the flag and gets shorter.

## Done when

1. On a terminal, `adlc-next update --yes` with a release, a branch or no target installs it without a question or the release picker.
2. With `--yes`, `adlc-next update main` installs the newest build of main, even when that build is older than the running core.
3. With `--yes`, an older release or an older build of another branch refuses with `update-older` and changes nothing.
4. Without `--yes`, update works as it does today.
5. Two `--yes` flags, or `--yes` with two targets, is a usage error that exits two.
6. The help for `update` names `--yes`.
7. The start notice for a core built from another commit drops its general update advice. It ends with one sentence that names `adlc-next update main --yes`.
8. Every other place that tells how to update the core names `--yes`, such as doctor's line for a core older than the repository. (added by the planning agent)

## Behavior choices

- `--yes` makes update act as it does without a terminal. With no target, it installs the newest release and shows no picker.
- Only `main` skips the check for an older core, as the owner answered. A step back to a release or another branch stays a person's yes on a terminal.
- With `--yes`, a release that is already installed is not installed again. Update prints that nothing changed, as without a terminal.
- The flag is `--yes` only. There is no `--force-yes` and no `-y`.
- `--yes` can come before or after the target.

## Out of scope

- The update form that `/adlc-next-update` opens in chat. The owner's choice there is already the confirmation.
- How the agent words the notice in chat. Only the core's text changes.

## Changed tests

- `crates/adlc-core/src/stale_core.rs`: the notice test checks the new, shorter text.
- `crates/adlc-core/tests/it/cli.rs`: the usage error test gains `--yes` rows.
- `crates/adlc-core/tests/it/doctor.rs`: the doctor test for an older core also checks that its update advice names `--yes`.

---

## Appendix

### Links

- [`crates/adlc-core/src/update.rs`](https://github.com/mentimeter/adlc-next/blob/180df210567cf330cc57a048e02bc572947efea1/crates/adlc-core/src/update.rs#L203-L207): changed. `run` decides that a terminal asks.
- [`crates/adlc-core/src/update.rs`](https://github.com/mentimeter/adlc-next/blob/180df210567cf330cc57a048e02bc572947efea1/crates/adlc-core/src/update.rs#L906-L915): changed. `install_branch` refuses an older build.
- [`crates/adlc-core/src/update.rs`](https://github.com/mentimeter/adlc-next/blob/180df210567cf330cc57a048e02bc572947efea1/crates/adlc-core/src/update.rs#L23-L24): changed. The usage text names `--yes`.
- [`crates/adlc-core/src/cli.rs`](https://github.com/mentimeter/adlc-next/blob/180df210567cf330cc57a048e02bc572947efea1/crates/adlc-core/src/cli.rs#L391-L399): changed. The local `update` form goes to `update::main`.
- [`crates/adlc-core/src/verbs.rs`](https://github.com/mentimeter/adlc-next/blob/180df210567cf330cc57a048e02bc572947efea1/crates/adlc-core/src/verbs.rs#L548-L564): changed. The `update` verb table entry and its help.
- [`crates/adlc-core/src/stale_core.rs`](https://github.com/mentimeter/adlc-next/blob/180df210567cf330cc57a048e02bc572947efea1/crates/adlc-core/src/stale_core.rs#L199-L206): changed. The update routes.
- [`crates/adlc-core/src/stale_core.rs`](https://github.com/mentimeter/adlc-next/blob/180df210567cf330cc57a048e02bc572947efea1/crates/adlc-core/src/stale_core.rs#L316-L332): changed. The build-commit notice and its route.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/180df210567cf330cc57a048e02bc572947efea1/docs/contract.md?plain=1#L8141-L8170): changed. The update command table and rules.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/180df210567cf330cc57a048e02bc572947efea1/docs/contract.md?plain=1#L8346-L8349): changed. The update routes.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/180df210567cf330cc57a048e02bc572947efea1/docs/contract.md?plain=1#L8363-L8370): changed. The build-commit notice.
- [`docs/troubleshooting.md`](https://github.com/mentimeter/adlc-next/blob/180df210567cf330cc57a048e02bc572947efea1/docs/troubleshooting.md?plain=1#L71-L71): changed. The `core:` row.

### Changes

- `crates/adlc-core/src/cli.rs`: the local `update` form reads `--yes` once, in any position, and passes it to `update::main`. A second `--yes` is a usage error. The literal stays in `cli.rs` so the verb table test finds it. Check 5.
- `crates/adlc-core/src/update.rs`: `main` takes the flag. `run` treats a terminal as absent when the flag is set, so no question and no picker. `install_branch` skips `refuse_older` when the flag is set and the branch is `main`. Releases and other branches still go through it. The usage text names `[--yes]`. Check 1, Check 2, Check 3, Check 4.
- `crates/adlc-core/src/verbs.rs`: the `update` entry gains a plain `--yes` flag, not owner-only, and its help line names it. Check 6.
- `crates/adlc-core/src/stale_core.rs`: `update_routes` says to run `adlc-next update` in the shell with `--yes` and a release tag or a branch. It keeps "Update the core." and "Run adlc-next update in the shell". It drops "It needs no terminal". `base_route` becomes one sentence that names `adlc-next update main --yes` just before the next start. Under Claude Code it keeps the new-session sentences. `build_base_notice_with` no longer appends the general routes. Check 7, Check 8.
- `docs/contract.md`: the update table gains the `--yes` rows and a rule for the flag, including that `main --yes` installs an older build. The routes and the build-commit notice text match the code. No check: docs.
- `docs/troubleshooting.md`: the `core:` row names `--yes`. No check: docs.

### Implementation choices

- New notice text, without Claude Code: "This core's build commit <c> <order> the run's base <b>, so the run checks its change with a core built from another commit. The run still starts. To match the base, run adlc-next update main --yes in the shell just before the next start."
- New routes text, without Claude Code: "Update the core. Run adlc-next update in the shell with --yes and a release tag such as v1.2.3 or a branch such as main. It has no time limit."
- The `update-older` next action keeps naming the command without `--yes`, so a person on a terminal answers the question.

### Test plan

Test: `crates/adlc-core/tests/it/cli.rs`
- New `on_a_terminal_yes_installs_without_a_question`: a table over `update --yes`, `update v9.9.9 --yes` and `update --yes main` in the `script` terminal, with empty input. Each installs, runs the new doctor, and prints no `[y/N]` and no picker.
- New `yes_installs_an_older_main_build`: a table over `update main --yes` and `update --yes main` with a build older than the running core, once on the `script` terminal and once without a terminal. Each installs and runs the new doctor, with no `update-older`.
- New `on_a_terminal_yes_refuses_an_older_release_or_branch`: a table over `update v0.0.1 --yes` and `update --yes some-branch` with an older build, on the terminal. Each refuses `update-older` and leaves the binary unchanged.
- Unchanged: the existing update tests keep the behavior without `--yes`.
  - `crates/adlc-core/tests/it/cli.rs`

### Checks

Check 1: `cargo test --offline -p adlc-core --test it cli::update::on_a_terminal_yes_installs_without_a_question`
Check 2: `cargo test --offline -p adlc-core --test it cli::update::yes_installs_an_older_main_build`
Check 3: `cargo test --offline -p adlc-core --test it cli::update::on_a_terminal_yes_refuses_an_older_release_or_branch`
Check 4: `cargo test --offline -p adlc-core --test it cli::update::without_a_terminal_an_update_installs_its_target_without_a_question`
Check 5: `cargo test --offline -p adlc-core --test it cli::update::update_usage_errors_exit_two`
Check 6: `cargo test --offline -p adlc-core --lib verbs::tests::help_names_each_visible_verb_and_its_flags`
Check 7: `cargo test --offline -p adlc-core --lib stale_core::tests::start_reports_a_build_commit_that_differs_from_the_run_base`
Check 8: `cargo test --offline -p adlc-core --test it doctor::doctor_says_the_core_is_older_than_the_repository_for_a_newer_key`
