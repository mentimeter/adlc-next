# Show gate failures by root cause and judge only the run's own ADLC work

## Intent

The gate comment lists many failures that come from a few causes, and most are wrong. The owner cannot act on them. The gate must name each cause in plain words and judge only the run's own ADLC work ([#3112](https://github.com/mentimeter/adlc-next/issues/3112)). An earlier run built this change and then lost its state; this run finishes and checks that build.

## Done when

1. When the gate finds no problem, the comment shows one row: "No problems found | Nothing".
2. A failing gate keeps the human-readable table of `Root cause | What to do`, with one row per cause. The step results match the causes, and the gate folds disclosure lines.
3. A run whose merged parent's commits stay on the branch passes on its own commits when main holds their changes. Otherwise the gate still asks for a restack.
4. The gate passes when a CI test job has not started, has not finished or failed, and says "Full test suite left to CI".
5. A feedback round with two plan approvals passes when each build runs on a plan that the owner approved. A build on an unapproved plan still fails.
6. Local ADLC builds are allowed for maintainers: a listed builder's local build shows only in the folded disclosures. The gate flags everyone else with a visible warning.
7. A listed builder's local build passes even where release builds are required, when `ADLC_BUILDERS` is set.
8. The contract and the gate vectors describe each change.

## Behavior choices

- The comment never asks the owner to rerun jobs or run commands: a product person cannot do that. Each action is "Nothing" or a sentence the owner gives their agent.
- The gate does not read the results of other CI workflows. If test CI fails, that is the test workflow's problem.
- A retroactive run that keeps behaviour without a failing test keeps its CI proof: its required CI checks must still pass.
- A GitHub variable that CI reads, such as `ADLC_BUILDERS=['<login>']`, lists the allowed builders. The gate checks the signer against it.
- The level meter already shows four symbols, such as `full ●●●○`. It does not change.

## Out of scope

- A branch behind main: it is normal, because people work long and main is always ahead. The gate does not refuse it or force a restack.
- Setting `ADLC_BUILDERS` in a repository: the owner sets it. Without it, every local build stays a visible warning.
- A run that recorded no parent branch tip: it keeps today's judged range.

## Changed tests

- `crates/adlc-gate/src/matrix.rs`: the layout tests move to the cause table and the folded disclosures.
- `crates/adlc-gate/tests/it/gate.rs`: the CI test, producer disclosure and round approval cases change.
- `crates/adlc-gate/tests/it/stack.rs`: the squash-merged parent scenario passes on the run's own commits.
- `crates/adlc-gate/tests/it/main.rs`: adds the comment and producer test modules.
- `conformance/vectors/gate/stacked-base.jsonl`: merged parents whose changes main holds now pass.
- `conformance/vectors/gate/feedback-round.jsonl`: rows for a second approval in a round.

---

## Appendix

### Links

- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc-gate/src/round_scope.rs`: read, as the local copy at the run base.

### Changes

The run base already holds the build commit of the earlier run. The build step checks it against each check and fixes only what fails.

- [`crates/adlc-gate/src/matrix.rs`](https://github.com/mentimeter/adlc-next/blob/75ce64c2d0a1d130db147bd5284c05741d2d4bea/crates/adlc-gate/src/matrix.rs#L432-L702) and [`crates/adlc-gate/src/lib.rs`](https://github.com/mentimeter/adlc-next/blob/75ce64c2d0a1d130db147bd5284c05741d2d4bea/crates/adlc-gate/src/lib.rs#L61-L300): the comment renders a `Root cause | What to do` table from cause records, then the step table, then `<details><summary>Disclosures</summary>`. A step that a cause names never shows ✅. Check 1, Check 2.
- [`crates/adlc-gate/src/stack.rs`](https://github.com/mentimeter/adlc-next/blob/75ce64c2d0a1d130db147bd5284c05741d2d4bea/crates/adlc-gate/src/stack.rs#L180-L285): `parent_finding` checks with `git merge-tree` whether main holds the merged parent's tip. Then the gate judges `links.stack.base..head` only and adds no restack finding. Check 3, Check 8.
- [`crates/adlc-gate/src/broad_tests.rs`](https://github.com/mentimeter/adlc-next/blob/75ce64c2d0a1d130db147bd5284c05741d2d4bea/crates/adlc-gate/src/broad_tests.rs#L48-L140): no host CI read; the `broad-tests` evidence checks stay; the note "Full test suite left to CI". Check 4.
- [`crates/adlc-gate/src/round_scope.rs`](https://github.com/mentimeter/adlc-next/blob/75ce64c2d0a1d130db147bd5284c05741d2d4bea/crates/adlc-gate/src/round_scope.rs#L333-L408): each build in a round needs an earlier person-signed approval of its plan; the head plan needs one too. Check 5.
- [`crates/adlc-gate/src/comment.rs`](https://github.com/mentimeter/adlc-next/blob/75ce64c2d0a1d130db147bd5284c05741d2d4bea/crates/adlc-gate/src/comment.rs#L63-L71), [`crates/adlc-gate/src/cli.rs`](https://github.com/mentimeter/adlc-next/blob/75ce64c2d0a1d130db147bd5284c05741d2d4bea/crates/adlc-gate/src/cli.rs#L118-L150), [`.github/workflows/gate.yml`](https://github.com/mentimeter/adlc-next/blob/75ce64c2d0a1d130db147bd5284c05741d2d4bea/.github/workflows/gate.yml#L119-L130) and [`crates/adlc/src/verify-ci-workflow.yml`](https://github.com/mentimeter/adlc-next/blob/75ce64c2d0a1d130db147bd5284c05741d2d4bea/crates/adlc/src/verify-ci-workflow.yml#L150-L160): the job passes `ADLC_BUILDERS`; the gate reads the verified committer login of each statement commit. Check 6.
- [`crates/adlc-gate/src/producer.rs`](https://github.com/mentimeter/adlc-next/blob/75ce64c2d0a1d130db147bd5284c05741d2d4bea/crates/adlc-gate/src/producer.rs#L42-L380): a local build whose statements a listed login signed goes to disclosures, also under `gate.requireOfficialBuild`. Check 6, Check 7.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/75ce64c2d0a1d130db147bd5284c05741d2d4bea/docs/contract.md?plain=1#L28005-L28085), [§10 round scope](https://github.com/mentimeter/adlc-next/blob/75ce64c2d0a1d130db147bd5284c05741d2d4bea/docs/contract.md?plain=1#L28193-L28200), [§10 broad tests and stacks](https://github.com/mentimeter/adlc-next/blob/75ce64c2d0a1d130db147bd5284c05741d2d4bea/docs/contract.md?plain=1#L29171-L29255) and [`docs/configuration.md`](https://github.com/mentimeter/adlc-next/blob/75ce64c2d0a1d130db147bd5284c05741d2d4bea/docs/configuration.md?plain=1#L623): describe each rule. Check 8.

### Implementation choices

- The preserved-behaviour CI read in [`checks.rs`](https://github.com/mentimeter/adlc-next/blob/75ce64c2d0a1d130db147bd5284c05741d2d4bea/crates/adlc-gate/src/checks.rs#L2386-L2394) stays.
- `ADLC_BUILDERS` is a JSON array with single or double quotes, or a comma list. Logins compare case-insensitively. A value that does not parse lists no builder and adds one visible warning.
- Unsigned, delegated run-key and unverified statements never count as a listed builder's.

### Test plan

- Test: `crates/adlc-gate/tests/it/comment.rs` for Check 1 and Check 2.
- Test: `crates/adlc-gate/tests/it/stack.rs`, `crates/adlc-gate/tests/it/gate.rs` and `crates/adlc-gate/tests/it/producer.rs` for Checks 3 to 8.
- Unchanged: they test other features that this change does not touch.
  - `apps/site/scripts/generate.test.ts`
  - `crates/adlc-paths/tests/it/main.rs`
- Unchanged: they build `HostVerification`, whose fields stay the same.
  - `crates/adlc-evidence/tests/it/identity.rs`
  - `crates/adlc-gate/tests/support/mod.rs`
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
