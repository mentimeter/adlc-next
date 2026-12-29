# Update the run branch with the default branch before the pull request is marked ready

## Intent

A pull request that ADLC marks ready for review can still conflict with the default branch. The owner wants the run branch brought up to date first. On a conflict, the agent tries to resolve it and flags it to the owner only when it is hard. Each update shows, with its own duration, in the run's replay and status.

## Done when

1. When the run wants its pull request ready and the run branch is behind the default branch, ADLC first merges the default branch in and pushes the merge. The run log records the result, the checked commit, the default branch commit, the changed files and the duration.
2. A run branch that already holds an earlier update merge on GitHub gets the next update on top of it, and the run still accepts the branch.
3. When that merge conflicts, the pull request stays a draft, and a ready pull request is refused. ADLC names the conflicting files and asks the agent to resolve them. A hard conflict is reported to the owner.
4. A resolution that only takes conflict sides passes. One that changes another file is refused. One with new lines is checked again before the pull request is marked ready.
5. The run's status shows the time of the update as its own number, apart from the rest of the step (added by the planning agent).
6. The run's replay shows the update as its own entry, with its duration and result.
7. While a conflict is open, the agent may change only the conflicting files and may run only the merge of the default branch, its abort and a plain commit.

## Behavior choices

- ADLC writes and pushes the update merge itself, so it can time the update. The agent does not use GitHub's update button.
- The update runs only when the run wants the pull request ready for review. A pull request that the owner's draft setting or an open decision keeps a draft is not updated.
- A stacked run, whose pull request targets its parent run's branch, is not updated. The run log records the skip.
- A branch that already holds the default branch tip is left as it is. The run log still records the check.
- After a clean merge, the run's own branch at home stays on the checked commit. Only the branch on GitHub gets the merge, as when a run closes.
- The agent resolves a conflict with a merge, never a rebase. A rebase would rewrite the commits that the run checked.

## Out of scope

- Updates of the branch at other moments, such as when the run opens the early draft.
- Updates of a stacked run's branch with its parent run's branch.
- Changes to the checks that a resolution gets. They stay the same as for a conflict that the owner resolves after the run.

## Changed tests

- `crates/adlc-next/tests/build/pull_request_step.rs`: new tests with a row for each case of the update and of each kind of resolution.
- `crates/adlc-evidence/tests/it/publication_probe.rs`: the update merge table gains a row for an update merge on top of an earlier one.
- `crates/adlc-next/tests/passes_gate/run_passes_gate.rs`: one new full run where a resolution with new lines is checked before the pull request is marked ready.
- `crates/adlc-next/tests/dashboard/dashboard_web.rs`: the replay test gains an update entry.
- `crates/adlc/src/timing.rs`: its unit tests gain `the_base_sync_has_its_own_time`, which sums a step's update events into the status time.

---

## Appendix

### Links

- [`crates/adlc/src/pull_request_step.rs`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/crates/adlc/src/pull_request_step.rs#L1250-L1259): `check_with` refuses any HEAD other than the certified commit. Changes to accept a resolution merge.
- [`crates/adlc/src/pull_request_step.rs`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/crates/adlc/src/pull_request_step.rs#L1299-L1329): `check_with` accepts an update merge head, then checks the draft state. The update goes here.
- [`crates/adlc/src/pull_request_step.rs`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/crates/adlc/src/pull_request_step.rs#L218-L259): `ready_refusal` tells the agent to run `gh pr ready`.
- [`crates/adlc/src/run_merge.rs`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/crates/adlc/src/run_merge.rs#L7-L38): `check` refuses `run-merge` for any merge in an open run. Changes to accept the resolution merge at `pull-request`.
- [`crates/adlc/src/resolution_round.rs`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/crates/adlc/src/resolution_round.rs#L57-L152): `start` opens a resolution round on a finished run. Reused unchanged.
- [`crates/adlc/src/engine/done.rs`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/crates/adlc/src/engine/done.rs#L1678-L1682): the `run-merge` check at `done`.
- [`crates/adlc/src/engine/done.rs`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/crates/adlc/src/engine/done.rs#L2474-L2496): the run finishes after `pull-request`. Changes to open the resolution round.
- [`crates/adlc-evidence/src/resolution.rs`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/crates/adlc-evidence/src/resolution.rs#L80-L120): `find` sorts a resolution into `mechanical`, `edited` or `outside`. Reused unchanged.
- [`crates/adlc-evidence/src/evidence.rs`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/crates/adlc-evidence/src/evidence.rs#L1068-L1099): `merge_certified` writes the close-time merge; private today.
- [`crates/adlc-evidence/src/evidence.rs`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/crates/adlc-evidence/src/evidence.rs#L1278-L1300): `push_run_branch` pushes the run branch fast-forward only.
- [`crates/adlc/src/timing.rs`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/crates/adlc/src/timing.rs#L53-L64): `phase` adds a named phase to the `done` line.
- [`crates/adlc/src/timing.rs`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/crates/adlc/src/timing.rs#L494-L507): `summary` builds the `status` timing.
- [`crates/adlc/src/dashboard/web.rs`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/crates/adlc/src/dashboard/web.rs#L668-L711): `replay_json` builds the replay timeline from log events.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/docs/contract.md?plain=1#L9632-L9657): the pull request check rules.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/docs/contract.md?plain=1#L10984-L11033): conflict resolutions after the certificate and the resolution round.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/docs/contract.md?plain=1#L20866-L20882): the `run-merge` rule.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/docs/contract.md?plain=1#L15449-L15466): `status`: timing.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/docs/contract.md?plain=1#L27599-L27621): the close-time merge of the run branch.

### Changes

- `crates/adlc-evidence/src/evidence.rs`, `crates/adlc-evidence/src/lib.rs`: a public `sync_run_branch(repo, branch, certified)` fetches origin's default branch. When its tip is already in origin's run branch, it returns `Current`. Otherwise it writes a merge with `merge_certified`'s code and pushes it fast-forward, never forced. The first parent is the certified commit when origin's run branch is at it, else origin's run branch head, which must be an update merge over the certified commit. The second parent is the default tip. It returns `Updated { head, default_tip, files }`, `Conflict { default_tip, files }` or `Failed`. The local branch stays at the certified commit. Check 1, Check 2.
- `crates/adlc-evidence/src/update_merge.rs`: `check` also accepts a first parent that is itself an update merge over HEAD, within `NESTED_LIMIT`, so a second update over an earlier update merge passes the head check. Check 2.
- `crates/adlc/src/pull_request_step.rs`: in `check_with`, when `expected_draft` is `Some(false)`, skip the sync for a stacked run and log `result: skipped`. Otherwise call the sync inside `timing::phase("base-sync", …)`. Append a `base-sync` log event: `ts`, `step`, `result` (`updated`, `current`, `conflict`, `resolved`, `skipped` or `failed`), `certified`, `defaultTip`, `head`, `files` (at most 50), `ms`. `Updated` refuses not-ready with "ADLC updated the branch; call done again". A `conflict` result refuses not-ready, or a ready pull request with `gh pr ready <n> --undo`: it names the files, `git merge origin/<default>`, the plain push, and the blocker report with `git merge --abort` when a conflict is hard. Check 1, Check 3.
- `crates/adlc/src/pull_request_step.rs`: the HEAD and pull request head checks also accept a merge where `resolution::find` gives `mechanical` or `edited`. `outside` refuses and names `git reset --keep <certified>`. `mechanical` goes on to ready. `edited` holds the draft and passes the step with a resolution flag. Check 3, Check 4.
- `crates/adlc/src/run_merge.rs`: `check` skips a merge at `pull-request` that `resolution::find` accepts over the certified commit. Check 4.
- `crates/adlc/src/engine/done.rs`: after the run finishes at `pull-request` with the resolution flag, call `resolution_round::start`. Its round reruns the checks and the `pull-request` tail, which then finds the branch current and marks ready. Check 4.
- `crates/adlc/src/timing.rs`: `summary` adds `baseSyncMs` per step, the sum of the step's `base-sync` event `ms`, or `null` without one. Check 5.
- `crates/adlc/src/dashboard/web.rs`: `replay_json` adds a `base-sync` entry for each event, with `durationMs` and a text by result. Check 6.
- `crates/adlc/src/pull_request_step.rs`, `crates/adlc/src/steps.rs`: on a conflict, the step writes `base-sync-conflict.json` in the run folder, listing the conflicting files and the default branch commit. While that file exists, `may_write_for` lists only those files at `pull-request`. Check 7.
- `crates/adlc-paths/src/decide.rs`, `crates/adlc-paths/src/shell/git.rs`: while that write list is not empty at `pull-request`, allow only `git merge origin/<default>`, `git merge --abort` and a plain `git commit` with `--no-edit`, `-m` or `-F`; every other form stays denied. Check 7.
- `docs/contract.md`: the update, the stacked-run skip and the agent's resolution in "`pull-request`", nested first parents in "Update merges", the `run-merge` exception, the command and write rules for a conflict, the event in "Timing in the log", the `base-sync` phase, and `baseSyncMs` in "`status`: timing". No check: docs.

### Implementation choices

- A clean merge keeps the certificate's patch id, so no checked step runs again. The pull request check already accepts this head.
- A resolution reuses the tiers and the resolution round that a conflict after the run gets. No new kind of check exists.
- An unreachable origin or a failed push logs `result: failed` and falls back to today's behavior, so a network problem never blocks the step.
- The `certified` field lets the replay and a later round tie each update to the commit that the run checked.

### Test plan

- Test: `crates/adlc-next/tests/build/pull_request_step.rs`, `base_sync_before_ready`: a table over a bare origin with rows for a behind branch, a current branch, a draft that the owner's setting holds, a stacked run and a conflict on a draft. It asserts the pushed head, the refusal text, the draft state and the `base-sync` event fields, `certified` among them.
- Test: `crates/adlc-next/tests/build/pull_request_step.rs`, `base_sync_conflict_asks_the_agent_to_resolve`: a table with rows for a conflict on a ready pull request, a hard conflict that the agent aborts, and a `mechanical`, an `edited` and an `outside` resolution. It asserts the refusal text, the draft state and the event `result`.
- Test: `crates/adlc-evidence/tests/it/publication_probe.rs`, `an_update_merge_on_origin_defers_the_push_and_other_changes_keep_a_refusal`: a new row, an update merge on top of an earlier update merge, defers the push.
- Test: `crates/adlc-next/tests/passes_gate/run_passes_gate.rs`, `an_edited_base_sync_resolution_is_checked_before_ready`: the one new full run. Only a full run reaches the finish of `pull-request`, the `run-merge` check at `done` and the resolution round.
- Test: `crates/adlc-next/tests/dashboard/dashboard_web.rs`, `run_rows_carry_their_chats_pull_request_and_replay`: a `base-sync` log line gives a replay entry with `durationMs`.
- Test: `conformance/vectors/path-rules/tool-before.jsonl`: new rows for an allowed merge, abort and plain commit, and for denied forms, while a conflict write list is open at `pull-request`.
- Unchanged: their runs have no origin to sync, so the update returns early:
  - `crates/adlc-next/tests/build/main.rs`
  - `crates/adlc-next/tests/lifecycle/lifecycle.rs`
  - `crates/adlc-next/tests/planning/eval.rs`
  - `crates/adlc-next/tests/planning/plan_review.rs`
  - `crates/adlc/src/pull_request_step/test_proof/tests.rs`
- Unchanged: the plan does not change the resolution tiers, the resolution round or the gates that call them; these tests cover the reused behavior:
  - `crates/adlc-evidence/tests/it/main.rs`
  - `crates/adlc-evidence/tests/it/resolution.rs`
  - `crates/adlc-review/tests/it/round.rs`
- Unchanged: their `no-edit` commit and shell rules are not changed by this plan:
  - `crates/adlc-gate/tests/it/gate.rs`
  - `crates/adlc-next/tests/build/merged_branch.rs`
  - `crates/adlc-next/tests/build/run_branch_push.rs`
  - `crates/adlc-packs/tests/it/base_proof.rs`
  - `crates/adlc-paths/tests/it/shell_environment.rs`
- Unchanged: its `durationMs` belongs to another app:
  - `apps/openchamber/test/service.test.ts`

### Checks

Check 1: `cargo nextest run -p adlc-next --test build base_sync_before_ready`
Check 2: `cargo nextest run -p adlc-evidence --test it an_update_merge_on_origin_defers_the_push_and_other_changes_keep_a_refusal`
Check 3: `cargo nextest run -p adlc-next --test build base_sync_conflict_asks_the_agent_to_resolve`
Check 4: `cargo nextest run -p adlc-next --test passes_gate an_edited_base_sync_resolution_is_checked_before_ready`
Check 5: `cargo nextest run -p adlc the_base_sync_has_its_own_time`
Check 6: `cargo nextest run -p adlc-next --test dashboard run_rows_carry_their_chats_pull_request_and_replay`
Check 7: `cargo nextest run -p adlc-paths tool_before_vectors_pass`
