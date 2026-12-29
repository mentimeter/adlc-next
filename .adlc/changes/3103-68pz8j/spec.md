# Keep run data off the run branch

## Intent

Keep run data off the run branch, so a run's pull request holds only its work commits and shows mostly the change
([#3103](https://github.com/mentimeter/adlc-next/issues/3103)). Today most commits of a run hold only run data: plan
files, reviewer answers, review verdicts and the run record. The run record lives on a ref under refs/adlc/, off the branch and off main.

## Done when

1. A run with a plan, a review finding and its fix ends with only its work commits on the branch. The first one holds the plan files, the run folder holds only `spec.md`, `ticket.json` and `practices.json`, and the run passes `verify`.
2. `done` takes a reviewer answer, a review verdict and a risk-check answer from the working tree, and the tree is clean after it.
3. An empty risk-check answer or an empty fixes file is stored nowhere, and the run still shows that its step ran. ADLC drops empty step files, and keeps clean reviewer answers only as evidence.
4. `stats --records`, the run report and the follow-ups list give the same output for a new run as before, read from the record ref.
5. A run record that is in a commit on `main` still counts in `stats --records`.
6. `verify` passes a run with test removals and no run record on the branch.
7. Plan files ride in the first work commit. Team review, retroactive runs and feedback-round plan revisions keep one plan commit, and each passes `verify`.
8. A stop during planning leaves the plan files in a commit.
9. Required: the early draft pull request opened before review still opens, and its description reads the spec from the pushed branch.
10. The run-record vectors pin the steps that write nothing to the branch at `done`.

## Behavior choices

- Delete the working copy: after `done` takes a step file, ADLC removes it from the working tree. The clean-tree rule stays as it is, and later agents get the content in their brief.
- New record ref: the run record goes to `refs/adlc/record/<ticket id>`, one ref per run, with a branch mirror like the other refs.
- Switch at next done: a run that started before this change follows the new rules from its next `done`. Step files that it already committed stay on its branch.
- Fetch record refs: `stats --records` and the dashboard fetch the record refs from origin first, best effort, and use the local refs when offline.

## Out of scope

- A force push of the run branch. The target is reached without rewriting pushed or stated commits.
- Folding `run-record.json` and `ticket.json` in the pull request diff. Issue #3102 covers it.
- Moving run state between machines through the reserved runs ref.

## Changed tests

- `crates/adlc/src/commit_subjects.rs`: rows that expect a plan commit after planning.
- `crates/adlc/src/review_step.rs`: the answers fold goes.
- `crates/adlc-gate/tests/it/gate.rs`: test removals and the approved spec are read off the branch.
- `crates/adlc-next/tests/passes_gate/run_passes_gate.rs`: a passing run holds no run-data commits.
- `crates/adlc-next/tests/review/review.rs`: reviewer answers are not committed.
- `crates/adlc-next/tests/review/review_statements.rs`: no answer commits.
- `crates/adlc-next/tests/lifecycle/resume.rs`: resume reads the record ref.
- `crates/adlc-next/tests/lifecycle/step_walk.rs`: no record commit.
- `crates/adlc-next/tests/build/mutation_step.rs`: no record commits between steps.
- `crates/adlc-next/tests/retroactive/retroactive_steps.rs`: one plan commit.
- `crates/adlc/src/plan_hygiene_tests.rs`: plan files read from the working tree.

---

## Appendix

### Links

- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc-base/src/run_data.rs`: read, at the run base. `folds`, `KEPT` and `folded_value` name the files that `done` now takes.
- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc-gate/src/checks.rs`: read, at the run base. `branch_test_removals` reads `test-removals.json` or the record at the head.
- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc-packs/src/steps.rs`: read, at the run base. `approved_spec` reads `spec.md` at the plan commit.
- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc-gate/src/round_scope.rs`: read, at the run base. `plan_at` reads the plan at step commits of a feedback round.
- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc-gate/tests/it/gate.rs`: read, at the run base. `plan_approval_on_base_passes` and `run_data_amended_into_head_matches_verbatim_subject` pin the rules that part 3 relies on.

### Changes

- Step files at `done`: [`crates/adlc-base/src/run_data.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc-base/src/run_data.rs#L125-L170) keeps the list of taken files (`folds`) and the empty-file rule (`folded_value`). `done` reads each such file from the working tree, checks it, stores it in run state and on the evidence ref, then removes the working copy (per D8). An empty risk-check answer or fixes file is dropped; a clean reviewer answer stays on the evidence ref only. Briefs of later agents carry the content: the test-first builder gets `premortem.json`, the `tests` reviewer gets `test-removals.json` ([`crates/adlc-review/src/packet.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc-review/src/packet.rs)). Check 2, Check 3.
- Answers fold: [`crates/adlc/src/review_step.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/review_step.rs#L9-L9) drops the commit instruction, and `fold_answer_commits` ([L210-L225](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/review_step.rs#L210-L225)) goes. Per D10, an older run switches at its next `done`; answer commits that it already made stay and are read by the existing record readers. Check 2.
- Run record: [`crates/adlc/src/run_record.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/run_record.rs#L1162-L1180) writes the record as a commit on `refs/adlc/record/<ticket id>` (per D9) instead of `chore(adlc): record the run` on the branch, for the finish and a stop; it pushes the ref, or its branch mirror ([`crates/adlc-evidence/src/remote.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc-evidence/src/remote.rs#L289-L300)). `committed_follow_ups`, `committed_stats` and `restore` ([L469-L495](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/run_record.rs#L469-L495)) read the ref first, then the branch. Check 1, Check 4, Check 8.
- Record readers: [`crates/adlc/src/record_stats.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/record_stats.rs#L187-L204) adds the record refs to the `git log --all` listing and dedupes by run; the dashboard stats in [`crates/adlc/src/dashboard/stats.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/dashboard/stats.rs) follow. Per D11, both fetch `refs/adlc/record/*` from origin first, best effort, and fall back to the local refs. Check 4, Check 5.
- The merge check: [`crates/adlc-gate/src/checks.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc-gate/src/checks.rs#L790-L830) reads the test removals from the step evidence when neither file is at the head, and keeps the two branch reads for older runs. Check 6.
- Plan files: the planning `done` in [`crates/adlc-packs/src/changes.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc-packs/src/changes.rs) makes no commit; the plan approval names the run base. At the first `done` after a work commit, ADLC amends the unpushed, unrecorded work commit with the plan files, before the clean check. [`approved_spec`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc-packs/src/steps.rs#L5624-L5665) reads the approved spec from run state. Team review, `approveElsewhere`, retroactive runs and feedback-round revisions keep one plan commit, folding unpushed, unrecorded earlier ones ([`crates/adlc-gate/src/round_scope.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc-gate/src/round_scope.rs#L52-L70) is unchanged). A stop in planning commits the plan files. Check 1, Check 7, Check 8.
- Early draft: [`crates/adlc/src/pull_request_step/early_draft.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/pull_request_step/early_draft.rs) keeps reading the spec at the pushed commit, which is now the first work commit. Check 9.
- Contract: [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/docs/contract.md?plain=1#L17279-L17320) "The run record", [Folded run files](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/docs/contract.md?plain=1#L17476-L17501), [the record commit and answers fold](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/docs/contract.md?plain=1#L17822-L17840), [Plan files commit](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/docs/contract.md?plain=1#L20704-L20728), [A clean tree for statements](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/docs/contract.md?plain=1#L26889-L26898) and [9.1 Refs](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/docs/contract.md?plain=1#L26015-L26027) describe the new rules. [`conformance/vectors/run-state/run-record.jsonl`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/conformance/vectors/run-state/run-record.jsonl) changes its `run-record.done-at-*` rows. Check 10.

### Implementation choices

- A commit that holds work and plan files takes the work subject. [`is_plan_files_commit`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/commit_subjects.rs#L143-L175) matches only plan-only commits, so the commit-subject check needs no new rule.
- ADLC never squashes a plan commit that a plan approval names; the gate then fails with "Wrong subject for `plan-approval`".
- The certificate names the last work commit.
- The record ref has a branch mirror like every other `refs/adlc/` ref (contract §9.1).
- The empty-file rule reuses `folded_value`. Empty `repeats` and `classic` lists are left out of the record's `stats`.

### Test plan

These files also get edits of existing cases for the new commit list.

- Test: `crates/adlc-next/tests/passes_gate/run_passes_gate.rs` gets the one new end-to-end test, `run_with_review_fix_keeps_only_work_commits`. Only the whole run from planning to `verify` shows the commit list, so no smaller test can replace it.
- Test: `crates/adlc-next/tests/review/review.rs` gets table rows for taken files and empty files.
- Test: `crates/adlc-next/tests/dashboard/run_record_vectors.rs` gets rows for a record on the ref and a record in a commit.
- Test: `crates/adlc-gate/tests/it/gate.rs` gets a row with test removals in the evidence only.
- Test: `crates/adlc-next/tests/planning/commit_plan_files.rs` gets rows for the three one-plan-commit cases.
- Test: `crates/adlc-next/tests/lifecycle/stop.rs` gets a row for a stop during planning.
- Test: `crates/adlc-next/tests/build/pull_request_step.rs` gets a row for the early draft after the first work commit.
- Unchanged: the gate reads the plan at given commits as before, and the approval rules stay.
  - `crates/adlc-gate/tests/it/config_only.rs`
  - `crates/adlc-gate/tests/it/retroactive.rs`
- Unchanged: the list of run-folder names (`listed`) and the practice rules stay.
  - `crates/adlc-evidence/tests/it/patch_id.rs`
  - `crates/adlc-gate/tests/it/main.rs`
  - `crates/adlc-gate/tests/it/practices.rs`
- Unchanged: remote decisions and their signatures keep their refs.
  - `crates/adlc-next/tests/owner/remote_decision.rs`
  - `crates/adlc-signals/tests/it/remote_signature.rs`
- Unchanged: they only declare modules or shared helpers.
  - `crates/adlc-next/tests/build/main.rs`
  - `crates/adlc-next/tests/dashboard/main.rs`
  - `crates/adlc-next/tests/planning/main.rs`
- Unchanged: lessons and the stats block read records through the same reader, and non-empty lists keep their shape.
  - `crates/adlc-next/tests/dashboard/learn.rs`
  - `crates/adlc-next/tests/dashboard/run_stats_vectors.rs`
- Unchanged: dispatch fallback does not depend on answer commits.
  - `crates/adlc-next/tests/lifecycle/dispatch_fallback.rs`
- Unchanged: a record already committed on a branch is still kept out of review input; packets only gain content for later agents.
  - `crates/adlc-review/tests/it/binary_files.rs`
  - `crates/adlc-review/tests/it/external_packs.rs`
  - `crates/adlc-review/tests/it/harness.rs`
  - `crates/adlc-review/tests/it/round.rs`
  - `crates/adlc-review/tests/it/scrub.rs`
  - `crates/adlc-review/tests/it/team_rules.rs`
  - `crates/adlc-review/tests/support/lint_packet.rs`
- CI runs `cargo fmt --check`, `cargo clippy -- -D warnings` and the full suite on `main`.

### Checks

Check 1: `cargo nextest run -p adlc-next --test passes_gate run_with_review_fix_keeps_only_work_commits`
Check 2: `cargo nextest run -p adlc-next --test review done_takes_step_files_from_the_working_tree`
Check 3: `cargo nextest run -p adlc-next --test review empty_step_files_leave_no_copy`
Check 4: `cargo nextest run -p adlc-next --test dashboard record_from_ref_gives_same_reports`
Check 5: `cargo nextest run -p adlc-next --test dashboard records_count_commit_and_ref_records`
Check 6: `cargo nextest run -p adlc-gate --test it test_removals_without_record_on_branch_pass`
Check 7: `cargo nextest run -p adlc-next --test planning one_plan_commit_cases`
Check 8: `cargo nextest run -p adlc-next --test lifecycle stop_during_planning_commits_plan_files`
Check 9: `cargo nextest run -p adlc-next --test build early_draft_pushes_plan_files_with_first_work_commit`
Check 10: `cargo nextest run -p adlc-next --test dashboard run_record_vectors_pass`
