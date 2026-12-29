# Show gate failures by root cause and judge only the run's own ADLC work

## Intent

The gate comment lists many failures that come from a few causes, and most are wrong. The owner cannot act on them. The gate must name each cause in plain words and judge only the run's own ADLC work ([#3112](https://github.com/mentimeter/adlc-next/issues/3112)).

## Done when

1. When the gate finds no problem, the comment shows one row: "No problems found | Nothing".
2. A failing gate keeps the human-readable table of `Root cause | What to do`, with one row per cause. The step results match the causes, and the gate folds disclosure lines.
3. A run whose merged parent's commits stay on the branch passes on its own commits when main holds their changes. Otherwise the gate still asks for a restack.
4. The gate passes when a CI test job has not started, has not finished or failed, and says "Full test suite left to CI".
5. A feedback round with two plan approvals passes when each build runs on a plan that the owner approved. A build on an unapproved plan still fails.
6. Local ADLC builds are allowed for maintainers: a listed builder's local build shows only in the folded disclosures. The gate flags everyone else with a visible warning.
7. Allow a listed builder's local build even where release builds are required, when `ADLC_BUILDERS` is set.
8. The contract and the gate vectors describe each change.

## Behavior choices

- The comment never asks the owner to rerun jobs or run commands: a product person cannot do that. Each action is "Nothing" or a sentence the owner gives their agent.
- The gate does not read the results of other CI workflows. It cares only about the validity of ADLC work and whether it was done through ADLC. If test CI fails, that is the test workflow's problem.
- Keep CI proof there for one route: a retroactive run that keeps behaviour without a failing test still needs its required CI checks to pass.
- A GitHub variable that CI reads lists the allowed builders, such as `ADLC_BUILDERS=['<login>']`. The gate checks the signer against it, not GitHub permissions.
- The level meter already shows four symbols, such as `full ●●●○`. It does not change.
- No new test: the meter and the job log report do not change.

## Out of scope

- A branch behind main: it is normal, because people work long and main is always ahead. The gate does not refuse it or force a restack.
- Setting `ADLC_BUILDERS` in a repository: the owner sets it. Without it, every local build stays a visible warning.
- A run that recorded no parent branch tip: it keeps today's judged range, because the gate cannot tell where its own commits start.

## Changed tests

- `crates/adlc-gate/src/matrix.rs`: the layout tests move to the cause table and the folded disclosures.
- `crates/adlc-gate/tests/it/gate.rs`: the CI test, producer disclosure and round approval cases change.
- `crates/adlc-gate/tests/it/stack.rs`: the squash-merged parent scenario passes on the run's own commits.
- `crates/adlc-gate/tests/it/main.rs`: adds the new comment test module.
- `conformance/vectors/gate/stacked-base.jsonl`: merged parents whose changes main holds now pass.
- `conformance/vectors/gate/feedback-round.jsonl`: rows for a second approval in a round.

---

## Appendix

### Links

- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc-gate/src/round_scope.rs`: read, as the local copy at the run base.

### Changes

- [`crates/adlc-gate/src/matrix.rs`](https://github.com/mentimeter/adlc-next/blob/97a05cb630bf775f45b1aafe93c4e9c3838d0803/crates/adlc-gate/src/matrix.rs#L478-L544) and [`crates/adlc-gate/src/lib.rs`](https://github.com/mentimeter/adlc-next/blob/97a05cb630bf775f45b1aafe93c4e9c3838d0803/crates/adlc-gate/src/lib.rs#L508-L565): the comment renders a `Root cause | What to do` table from cause records, then the step table, then `<details><summary>Disclosures</summary>`. A step that a cause names never shows ✅. Check 1, Check 2.
- [`crates/adlc-gate/src/stack.rs`](https://github.com/mentimeter/adlc-next/blob/97a05cb630bf775f45b1aafe93c4e9c3838d0803/crates/adlc-gate/src/stack.rs#L130-L230): `parent_finding` computes `changes_on_base` with `git merge-tree --write-tree base tip`, as `restack` does. When the parent merged and main holds its tip's changes, the gate judges `links.stack.base..head` for signals, patch ids and subjects, and adds no restack finding. Check 3.
- [`crates/adlc-gate/src/broad_tests.rs`](https://github.com/mentimeter/adlc-next/blob/97a05cb630bf775f45b1aafe93c4e9c3838d0803/crates/adlc-gate/src/broad_tests.rs#L54-L214): drop the host CI read; keep the `broad-tests` evidence checks; return the note "Full test suite left to CI". Check 4.
- [`crates/adlc-gate/src/round_scope.rs`](https://github.com/mentimeter/adlc-next/blob/97a05cb630bf775f45b1aafe93c4e9c3838d0803/crates/adlc-gate/src/round_scope.rs#L333-L370): each `build` in a round whose change commit holds a plan other than the round baseline's needs an earlier person-signed passing approval of that plan in the round. The head plan needs one too. Check 5.
- [`crates/adlc-gate/src/comment.rs`](https://github.com/mentimeter/adlc-next/blob/97a05cb630bf775f45b1aafe93c4e9c3838d0803/crates/adlc-gate/src/comment.rs#L13-L63): a new `Comments` method returns the GitHub login of a statement commit's verified committer from the commits API. Its default returns an error, so other hosts keep the visible warning. `HostVerification` does not change. Check 6.
- [`crates/adlc-gate/src/cli.rs`](https://github.com/mentimeter/adlc-next/blob/97a05cb630bf775f45b1aafe93c4e9c3838d0803/crates/adlc-gate/src/cli.rs#L118-L126), [`.github/workflows/gate.yml`](https://github.com/mentimeter/adlc-next/blob/97a05cb630bf775f45b1aafe93c4e9c3838d0803/.github/workflows/gate.yml#L119-L129) and [`crates/adlc/src/verify-ci-workflow.yml`](https://github.com/mentimeter/adlc-next/blob/97a05cb630bf775f45b1aafe93c4e9c3838d0803/crates/adlc/src/verify-ci-workflow.yml#L46-L70): the job passes `ADLC_BUILDERS: ${{ vars.ADLC_BUILDERS }}`, and verify reads it from the environment. Check 6.
- [`crates/adlc-gate/src/producer.rs`](https://github.com/mentimeter/adlc-next/blob/97a05cb630bf775f45b1aafe93c4e9c3838d0803/crates/adlc-gate/src/producer.rs#L121-L277): an unofficial or missing build whose statements a listed login signed goes to disclosures, also under `gate.requireOfficialBuild`. A version below `gate.minToolVersion` keeps today's rule. Check 6, Check 7.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/97a05cb630bf775f45b1aafe93c4e9c3838d0803/docs/contract.md?plain=1#L27986-L28075), [§10 round scope](https://github.com/mentimeter/adlc-next/blob/97a05cb630bf775f45b1aafe93c4e9c3838d0803/docs/contract.md?plain=1#L28164-L28184) and [§10 broad tests and stacks](https://github.com/mentimeter/adlc-next/blob/97a05cb630bf775f45b1aafe93c4e9c3838d0803/docs/contract.md?plain=1#L29150-L29243): describe each rule; [`docs/configuration.md`](https://github.com/mentimeter/adlc-next/blob/97a05cb630bf775f45b1aafe93c4e9c3838d0803/docs/configuration.md?plain=1) names `ADLC_BUILDERS`. New rows in `stacked-base.jsonl` and `feedback-round.jsonl` pin the rules. Check 8.

### Implementation choices

- The preserved-behaviour CI read in [`checks.rs`](https://github.com/mentimeter/adlc-next/blob/97a05cb630bf775f45b1aafe93c4e9c3838d0803/crates/adlc-gate/src/checks.rs#L4828-L4900) stays.
- Findings that no known cause matches each get their own row.
- `ADLC_BUILDERS` is a list of GitHub logins: a JSON array with single or double quotes, or a comma list. Logins compare case-insensitively.
- A value that does not parse lists no builder and adds one visible warning that names the variable.
- A build counts as a listed builder's only when each of its statements has a verified signature by a listed login. Unsigned, delegated run-key and unverified statements never count.

### Test plan

- Test: `crates/adlc-gate/tests/it/comment.rs`, a new module of the `it` target, for Check 1 and Check 2.
- Test: `crates/adlc-gate/tests/it/stack.rs`, `crates/adlc-gate/tests/it/gate.rs`, `crates/adlc-gate/tests/it/producer.rs`, a new module for Check 6 and Check 7.
- Unchanged: they test other features that this change does not touch.
  - `apps/site/scripts/generate.test.ts`
  - `crates/adlc-paths/tests/it/main.rs`
- Unchanged: they build `HostVerification`, whose fields stay the same.
  - `crates/adlc-evidence/tests/it/identity.rs`
  - `crates/adlc-evidence/tests/it/main.rs`
  - `crates/adlc-evidence/tests/it/sign.rs`
  - `crates/adlc-evidence/tests/it/waiver.rs`
  - `crates/adlc-gate/tests/support/mod.rs`
  - `crates/adlc-next/tests/owner/approval_signing.rs`
  - `crates/adlc-next/tests/review/review_statements.rs`
  - `crates/adlc-next/tests/signals/signals.rs`
- CI tools: `cargo fmt`, `cargo clippy`.

### Checks

Check 1: `cargo nextest run -p adlc-gate comment_without_problems_shows_one_nothing_row`
Check 2: `cargo nextest run -p adlc-gate comment_shows_one_row_per_root_cause`
Check 3: `cargo nextest run -p adlc-gate merged_parent_commits_stay_out_of_the_judged_range`
Check 4: `cargo nextest run -p adlc-gate broad_tests_in_ci_never_read_ci_results`
Check 5: `cargo nextest run -p adlc-gate feedback_round_vectors_pass`
Check 6: `cargo nextest run -p adlc-gate local_builds_of_listed_builders_go_to_disclosures`
Check 7: `cargo nextest run -p adlc-gate listed_builders_pass_where_release_builds_are_required`
Check 8: `cargo nextest run -p adlc-gate stacked_base_vectors_pass`
