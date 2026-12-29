# Update the run branch with the default branch before the pull request is marked ready

## Intent

A pull request that ADLC marks ready for review can still conflict with the default branch. The owner wants the run branch brought up to date first, and a conflict reported instead of a ready pull request. The owner also wants each update visible, with its own duration, in the run's replay and status.

## Done when

1. When the run wants its pull request ready and the run branch is behind the default branch, ADLC first merges the default branch in and pushes the merge. The run log records the result, the default branch commit, the changed files and the duration.
2. When that merge conflicts, the pull request stays a draft. The owner gets a message that names the conflicting files, and the run log records the conflict.
3. The run's status shows the time of the update as its own number, apart from the rest of the step (added by the planning agent).
4. The run's replay shows the update as its own entry, with its duration and result.

## Behavior choices

- The update runs only when the run wants the pull request ready for review. A pull request that the owner's draft setting or an open decision keeps a draft is not updated.
- A branch that already holds the default branch tip is left as it is. The run log still records the check.
- The run's own branch at home stays on the checked commit. Only the branch on GitHub gets the merge, as when a run closes.

## Out of scope

- Updates of the branch at other moments, such as when the run opens the early draft.
- A rebase of the run branch.
- Changes to how a later feedback round treats the merge.

## Changed tests

- `crates/adlc-next/tests/build/pull_request_step.rs`: new tests for a behind branch, a current branch and a conflict.
- `crates/adlc-next/tests/dashboard/dashboard_web.rs`: the replay test gains an update entry.
- `crates/adlc/src/timing.rs`: its unit tests gain `the_base_sync_has_its_own_time`, which sums a step's update events into the status time.

---

## Appendix

### Links

- [`crates/adlc/src/pull_request_step.rs`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/crates/adlc/src/pull_request_step.rs#L218-L259): `ready_refusal` tells the agent to run `gh pr ready`.
- [`crates/adlc/src/pull_request_step.rs`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/crates/adlc/src/pull_request_step.rs#L1299-L1329): `check_with` accepts an update merge head, then checks the draft state.
- [`crates/adlc/src/pull_request_step.rs`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/crates/adlc/src/pull_request_step.rs#L341-L366): `draft_hold_line` writes the owner line of a draft hold.
- [`crates/adlc/src/run_merge.rs`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/crates/adlc/src/run_merge.rs#L64-L72): `updates_certified` recognises an update merge over the certified commit.
- [`crates/adlc-evidence/src/evidence.rs`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/crates/adlc-evidence/src/evidence.rs#L1068-L1099): `merge_certified` writes the close-time merge; private today.
- [`crates/adlc-evidence/src/evidence.rs`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/crates/adlc-evidence/src/evidence.rs#L1278-L1300): `push_run_branch` pushes the run branch fast-forward only.
- [`crates/adlc/src/timing.rs`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/crates/adlc/src/timing.rs#L53-L64): `phase` adds a named phase to the `done` line.
- [`crates/adlc/src/timing.rs`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/crates/adlc/src/timing.rs#L494-L507): `summary` builds the `status` timing.
- [`crates/adlc/src/dashboard/web.rs`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/crates/adlc/src/dashboard/web.rs#L668-L711): `replay_json` builds the replay timeline from log events.
- [`crates/adlc/src/rebase.rs`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/crates/adlc/src/rebase.rs#L454-L460): the `rebase` event, the pattern for a new log event.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/docs/contract.md?plain=1#L9634-L9657): the pull request check rules.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/docs/contract.md?plain=1#L15449-L15466): `status`: timing.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/docs/contract.md?plain=1#L36519-L36530): the `done` line phases.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/d91339c56761795f07742c77c5e4aa1a439822a1/docs/contract.md?plain=1#L27599-L27621): the close-time merge of the run branch.

### Changes

- `crates/adlc-evidence/src/evidence.rs`, `crates/adlc-evidence/src/lib.rs`: a public `sync_run_branch(repo, branch, certified)` fetches origin's default branch. When its tip is already in origin's run branch, it returns `Current`. Otherwise it writes a merge of origin's run branch head and that tip with `merge_certified`'s code and pushes it fast-forward. It returns `Updated { head, default_tip, files }` or `Conflict { default_tip, files }`. The local branch stays at the certified commit. Checks 1, 2.
- `crates/adlc/src/pull_request_step.rs`: in `check_with`, after the head check and before `ready_refusal`, when `expected_draft` is `Some(false)`, call the sync inside `timing::phase("base-sync", …)`. Append a `base-sync` log event: `ts`, `step`, `result` (`updated`, `current`, `conflict` or `failed`), `defaultTip`, `head`, `files` (at most 50), `ms`. `Updated` refuses not-ready with "ADLC updated the branch; call done again". `Conflict` makes `expected_draft` and `draft_hold_line` hold the draft and name the files. Checks 1, 2.
- `crates/adlc/src/timing.rs`: `summary` adds `baseSyncMs` per step, the sum of the step's `base-sync` event `ms`, or `null` without one. Check 3.
- `crates/adlc/src/dashboard/web.rs`: `replay_json` adds a `base-sync` entry for each event, with `durationMs` and a text by result. Check 4.
- `docs/contract.md`: the update in "`pull-request`", the event in "Timing in the log", the `base-sync` phase, and `baseSyncMs` in "`status`: timing". No check: docs.

### Implementation choices

- A clean merge of the default branch keeps the certificate's patch id, so no checked step runs again. The pull request check already accepts this head.
- An unreachable origin or a failed push logs `result: failed` and falls back to today's behavior, so a network problem never blocks the step.

### Test plan

- Test: `crates/adlc-next/tests/build/pull_request_step.rs`, `base_sync_before_ready`: a table over a bare origin with rows for a behind branch, a current branch and a draft that the owner's setting holds. It asserts the pushed merge, the refusal text and the `base-sync` event fields.
- Test: `crates/adlc-next/tests/build/pull_request_step.rs`, `base_sync_conflict_holds_the_draft`: the check holds the draft, the owner line names the file, and the event has `result: conflict`.
- Test: `crates/adlc-next/tests/dashboard/dashboard_web.rs`, `run_rows_carry_their_chats_pull_request_and_replay`: a `base-sync` log line gives a replay entry with `durationMs`.
- Unchanged: `crates/adlc-evidence/tests/it/publication_probe.rs`: `push_run_branch` and the close-time merge keep their behavior; the new function only reuses their code.
- Unchanged: their runs have no origin to sync, so the new update step returns early and the draft checks stay the same:
  - `crates/adlc-next/tests/build/main.rs`
  - `crates/adlc-next/tests/lifecycle/lifecycle.rs`
  - `crates/adlc-next/tests/planning/eval.rs`
  - `crates/adlc-next/tests/planning/plan_review.rs`
  - `crates/adlc/src/pull_request_step/test_proof/tests.rs`
- Unchanged: `apps/openchamber/test/service.test.ts`: its `durationMs` belongs to another app.

### Checks

Check 1: `cargo nextest run -p adlc-next --test build base_sync_before_ready`
Check 2: `cargo nextest run -p adlc-next --test build base_sync_conflict_holds_the_draft`
Check 3: `cargo nextest run -p adlc the_base_sync_has_its_own_time`
Check 4: `cargo nextest run -p adlc-next --test dashboard run_rows_carry_their_chats_pull_request_and_replay`
