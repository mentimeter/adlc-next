# Keep good fixes when a review fix fails its checks

## Intent

A review fix that fails its checks must not block the run, and it must not cost the fixes that work. Today the agent cannot make the revert commit, one bad fix reverts all fixes, and progress still uses tries.

The agreed plan is in [issue 3128](https://github.com/mentimeter/adlc-next/issues/3128). The work is one pull request with three commits, in the order below. Each commit passes its tests alone.

## Done when

1. When a review fix still fails after the last try, ADLC reverts and commits it itself, at the review step and at each later step that proves the fix. The agent makes no commit, the tree is clean, and the next `done` passes.
2. When ADLC cannot make the revert commit, the owner question names the exact commit command and says whether the restore or the commit failed. After the owner runs it, `done` passes.
3. The revert commit holds a file that the fix added or deleted, and leaves out an unrelated staged file.
4. The revert commit passes a commit-subject pattern that refuses `chore(adlc)` subjects. Another commit with the same subject is still refused.
5. After a failed rerun, the fixing agent may give up one fix with the reason `fails-checks`. The reply is refused without a failed rerun, and when it gives up every finding while code changes remain.
6. When the rerun then passes, only the given-up finding is not fixed, with `fails-checks: <detail>`, in the not-fixed list that the pull request shows. This holds at the review step, at the other model's review and in the final round of Low findings.
7. When the rerun still fails on the last try, ADLC reverts everything. The given-up finding keeps its `fails-checks` reason; the others get the revert's reason.
8. A rerun that fails only in tests that no earlier rerun at this step failed adds no try, at most 3 times for each step. The first failure, a repeated test, and a 4th such failure count as usual.
9. A rerun failure whose list of failed tests is not complete counts as usual.

## Behavior choices

- ADLC makes the revert commit with commit hooks turned off. Signing follows the repository's git settings.
- A given-up finding never becomes a follow-up.
- Later steps that prove the fix keep the full revert.
- The worst case is 6 reruns before the full revert. A test that fails only on a busy machine looks like a new failure; the cap of 3 limits the cost.

## Out of scope

- One commit for each finding, with ADLC searching for the bad commit. The fixing agent names the bad fix instead.
- A rule that a `fails-checks` reply must change the diff, or a cap of one given-up finding for each try.
- A narrow permission that lets the agent run the revert commit.

## Changed tests

- `crates/adlc-next/tests/review/review.rs`: `a_fix_that_fails_its_checks_is_reverted` no longer makes the commit.
- `crates/adlc-next/tests/passes_gate/run_passes_gate.rs`: `review_fix_reruns_the_checks_on_the_final_head` no longer makes the revert commit.
- `crates/adlc-review/tests/it/round.rs`: the direct `revert()` calls expect a committed revert.
- `crates/adlc/src/commit_subjects.rs`: new rows in `done_refuses_only_unpushed_run_commits_that_break_the_pattern`.
- `crates/adlc/src/engine.rs`: new unit tests in its test module for the try count of a rerun that fails only in new tests.

---

## Appendix

### Links

- [`crates/adlc-review/src/revert.rs`](https://github.com/mentimeter/adlc-next/blob/1049ea032a1d8a267267a7c089aa4896a31fa3a6/crates/adlc-review/src/revert.rs#L73-L248): `revert()` restores, saves state, then returns the commit line for the agent. Changes.
- [`crates/adlc/src/review_revert.rs`](https://github.com/mentimeter/adlc-next/blob/1049ea032a1d8a267267a7c089aa4896a31fa3a6/crates/adlc/src/review_revert.rs#L103-L127): calls `revert()` and writes the `review-fix-reverted` log event. Changes.
- [`crates/adlc/src/engine.rs`](https://github.com/mentimeter/adlc-next/blob/1049ea032a1d8a267267a7c089aa4896a31fa3a6/crates/adlc/src/engine.rs#L1622-L1637): the free cases and the last-try check. Changes.
- [`crates/adlc/src/engine.rs`](https://github.com/mentimeter/adlc-next/blob/1049ea032a1d8a267267a7c089aa4896a31fa3a6/crates/adlc/src/engine.rs#L2513-L2532): the refusal that asks the agent to commit. Changes.
- [`crates/adlc-review/src/fix.rs`](https://github.com/mentimeter/adlc-next/blob/1049ea032a1d8a267267a7c089aa4896a31fa3a6/crates/adlc-review/src/fix.rs#L5-L113): `OWNER_REASON`, `BRIEF` and `parse_reply`. Changes.
- [`crates/adlc-review/src/step.rs`](https://github.com/mentimeter/adlc-next/blob/1049ea032a1d8a267267a7c089aa4896a31fa3a6/crates/adlc-review/src/step.rs#L3154-L3175): `rerun_failure` and `clear_rerun_failure`. Changes.
- [`crates/adlc-review/src/step.rs`](https://github.com/mentimeter/adlc-next/blob/1049ea032a1d8a267267a7c089aa4896a31fa3a6/crates/adlc-review/src/step.rs#L640-L660): `may_write_kind` gives no writes at phase `Passed`. Unchanged.
- [`crates/adlc-review/src/state.rs`](https://github.com/mentimeter/adlc-next/blob/1049ea032a1d8a267267a7c089aa4896a31fa3a6/crates/adlc-review/src/state.rs#L100-L110): `pending_fix` and `RevertedFix`. Changes.
- [`crates/adlc/src/state.rs`](https://github.com/mentimeter/adlc-next/blob/1049ea032a1d8a267267a7c089aa4896a31fa3a6/crates/adlc/src/state.rs#L510-L515): `flail` holds the try counts. Changes.
- [`crates/adlc/src/commit_subjects.rs`](https://github.com/mentimeter/adlc-next/blob/1049ea032a1d8a267267a7c089aa4896a31fa3a6/crates/adlc/src/commit_subjects.rs#L108-L215): `unsettled_commits` and `core_wrote`. Changes.
- [`crates/adlc/src/stopped_run_page.rs`](https://github.com/mentimeter/adlc-next/blob/1049ea032a1d8a267267a7c089aa4896a31fa3a6/crates/adlc/src/stopped_run_page.rs#L261-L278): the pattern for ADLC's own commit. Unchanged.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/1049ea032a1d8a267267a7c089aa4896a31fa3a6/docs/contract.md?plain=1#L9495-L9545): "Review: a fix that fails its checks". Changes.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/1049ea032a1d8a267267a7c089aa4896a31fa3a6/docs/contract.md?plain=1#L9355-L9395): "Review: fixes". Changes.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/1049ea032a1d8a267267a7c089aa4896a31fa3a6/docs/contract.md?plain=1#L20003-L20030): "Rules for `done`: tries and handover". Changes.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/1049ea032a1d8a267267a7c089aa4896a31fa3a6/docs/contract.md?plain=1#L34493-L34503): `commit.subjectPattern` exempts ADLC's own commits. Changes.
- [`conformance/vectors/review/fixer-replies.jsonl`](https://github.com/mentimeter/adlc-next/blob/1049ea032a1d8a267267a7c089aa4896a31fa3a6/conformance/vectors/review/fixer-replies.jsonl#L1-L9): fixer reply vectors. Changes.
- [`crates/adlc-next/tests/review/review.rs`](https://github.com/mentimeter/adlc-next/blob/1049ea032a1d8a267267a7c089aa4896a31fa3a6/crates/adlc-next/tests/review/review.rs#L1079-L1281): `a_fix_that_fails_its_checks_is_reverted`. Changes.
- [`crates/adlc-next/tests/passes_gate/run_passes_gate.rs`](https://github.com/mentimeter/adlc-next/blob/1049ea032a1d8a267267a7c089aa4896a31fa3a6/crates/adlc-next/tests/passes_gate/run_passes_gate.rs#L6720-L6740): commits the revert by hand. Changes.
- [`crates/adlc-review/tests/it/round.rs`](https://github.com/mentimeter/adlc-next/blob/1049ea032a1d8a267267a7c089aa4896a31fa3a6/crates/adlc-review/tests/it/round.rs#L1001-L1040): `fixer_reply_vectors_pass`. Changes.
- [`crates/adlc-review/tests/it/round.rs`](https://github.com/mentimeter/adlc-next/blob/1049ea032a1d8a267267a7c089aa4896a31fa3a6/crates/adlc-review/tests/it/round.rs#L1995-L2130): direct `revert()` calls. Changes.

### Changes

Commit 1, `fix(review): commit the revert of a failed review fix 🩹`:

- `revert.rs`, `review_revert.rs`: before the restore, write a pending-revert record (HEAD before, snapshot, paths, findings). Restore, then commit only `restore.commit` with `adlc_evidence::git_checkout_command`, `--no-verify`, `MESSAGE`. No commit when that list is empty. Then save state and log once. Record the commit id. Check 1, Check 3.
- `engine.rs`: the `Restored` refusal's next action is "Call done.". `done` completes a pending revert before its clean-tree check; each part is safe to run again. Check 1.
- A failed commit opens the owner handover with the exact `git commit` line and says whether the restore or the commit failed. The next `done` finds the owner's commit and completes the revert. Check 2.
- `commit_subjects.rs`: exempt the recorded commit id. Exempt an owner recovery commit only when it has `MESSAGE` and changes exactly the recorded paths to the snapshot's content. Check 4.
- `docs/contract.md`: "Review: a fix that fails its checks" and the `commit.subjectPattern` list of ADLC's own commits. No check: docs.

Commit 2, `fix(review): let the fixer give up one fix that fails its checks 🩹`:

- `fix.rs`: add `FAILS_CHECKS_REASON = "fails-checks"`. `parse_reply` takes whether a rerun failed in this fix round; it refuses `fails-checks` without one, naming the entry by position. Refuse a reply that gives up every finding while code changes remain. The brief explains the option after a failed rerun. Check 5.
- `step.rs`, `state.rs`: the finding becomes not fixed with `fails-checks: <detail>`, never a follow-up, then the rerun runs on what is left. Save the checked give-up list with each failed try; each new try replaces it. Check 6.
- `revert.rs`: a full revert applies the saved list first and leaves those findings out of the reverted ids. Check 7.
- `docs/contract.md`: "Review: fixes". No check: docs.

Commit 3, `fix(core): add no try for a rerun that fails only in new tests 🩹`:

- `engine.rs`, `state.rs`: next to the free cases, before the last-try check. Read failed test names, with test target, from the current rerun. Free only when an earlier rerun failed at this step since the try count was cleared, and no current name failed before; at most 3 for each step. Add every failure's names; clear them wherever `flail` for the step is cleared. Check 8.
- No names, a timeout, a setup error, a cut list or unreadable output counts as usual. Check 9.
- `docs/contract.md`: "Rules for `done`: tries and handover". No check: docs.

### Implementation choices

- Read each detail again on this branch: the plan was written from a branch that changed `fix.rs`, `step.rs` and the contract.
- Put new rows in existing test tables; add test functions only in existing modules of the `review` and `it` targets and the `engine.rs` test module.

### Test plan

- Test: `crates/adlc-next/tests/review/review.rs` for Checks 1 and 2. Check 2 is the one new end-to-end test: owner recovery crosses `done`, the handover and the commit.
- Test: `crates/adlc-review/tests/it/round.rs` for Checks 3, 6 and 7.
- Test: `conformance/vectors/review/fixer-replies.jsonl` for Check 5.
- Checks 4, 8 and 9 run unit tests listed under Changed tests.
- Unchanged: `crates/adlc-next/tests/build/main.rs`: it only declares the `commit_subjects` test module.
- Unchanged: `crates/adlc-next/tests/build/commit_subjects.rs`: it checks that `revert::MESSAGE` is a conventional subject; the message stays.
- Unchanged: they use `MESSAGE` names of the run record, not the revert message.
  - `crates/adlc-next/tests/build/mutation_step.rs`
  - `crates/adlc-next/tests/lifecycle/step_walk.rs`
  - `crates/adlc-next/tests/review/review_statements.rs`
- Unchanged: `crates/adlc-next/tests/review/review_listed_commands.rs`: it sets `pending_fix: None`; new state fields have defaults.
- Unchanged: `crates/adlc-review/tests/it/binary_files.rs`: it calls the reviewer's `findings::parse_reply`, not the fixer's.
- Unchanged: `crates/adlc-review/tests/it/second_opinion.rs`: `may_write_kind` does not change.
- Unchanged: `crates/adlc-evidence/tests/it/publication.rs`: `git_checkout_command` is only called, not changed.
- Unchanged: they use `--no-verify` for their own commits, which this plan does not touch.
  - `crates/adlc-paths/tests/it/commit_trailers.rs`
  - `crates/adlc-paths/tests/it/minimal_commit.rs`
  - `crates/adlc-paths/tests/it/planning_commit.rs`
  - `crates/adlc-paths/tests/it/shell_environment.rs`

### Checks

Check 1: `cargo nextest run -p adlc-next --test review a_fix_that_fails_its_checks_is_reverted`
Check 2: `cargo nextest run -p adlc-next --test review a_revert_commit_that_fails_asks_the_owner`
Check 3: `cargo nextest run -p adlc-review --test it a_revert_commits_only_the_paths_of_the_fix`
Check 4: `cargo nextest run -p adlc done_refuses_only_unpushed_run_commits_that_break_the_pattern`
Check 5: `cargo nextest run -p adlc-review --test it fixer_reply_vectors_pass`
Check 6: `cargo nextest run -p adlc-review --test it a_fixer_gives_up_a_fix_that_fails_its_checks`
Check 7: `cargo nextest run -p adlc-review --test it a_full_revert_keeps_the_given_up_reason`
Check 8: `cargo nextest run -p adlc a_rerun_that_fails_only_in_new_tests_adds_no_try`
Check 9: `cargo nextest run -p adlc a_rerun_failure_without_a_complete_test_list_counts`
