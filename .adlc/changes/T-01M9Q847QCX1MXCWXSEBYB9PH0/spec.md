# Start a merged branch's request from the latest default branch

## Intent

A start on a branch whose pull request is already merged continues from origin's latest default branch in a new session. It never asks and never refuses.

- After a squash merge, the branch's commits still look unchecked, so start treats them as existing work.
- The planner then had to ask the owner whether new work belongs to a merged pull request.
- A stale local ref of the default branch hides the merge from the stale-base check.
- The owner wants adlc-next to always run: when in doubt, start from origin's default branch and continue.

Boundary: branches that are not merged keep today's behavior.

## Done when

1. `start` with a request on a squash-merged branch replies with the new-work hand-off and creates no run, no existing-work record and no question.
2. `start` with a request finds the merge when the local ref of origin's default branch is older than origin, and the local ref stays where it was.
3. `start` with no request on a merged branch hands off with no request, creates no run, and tells the agent to ask the owner for the next request after the move.
4. A branch that is not merged, or that has new commits after its merge, keeps today's existing-work path and relation question.
5. On a merged branch, `start` hands off even with `worktree.mode` set to `off` or `ask`, and from a linked worktree outside OpenChamber.
6. In OpenChamber, a merged branch in a linked worktree hands off with a move that starts from origin's default branch.
7. `/adlc-next <request>` on a merged branch hands off as new work without the worktree question and without the "this branch or new work" question.
8. When no worktree can be made, in eval mode or after a failed worktree write, `start` with a request begins a normal run here as new work, with no existing-work record and no question.

## Behavior choices

- A branch counts as merged when merging it into origin's latest default branch would change no file. Squash, rebase and merge commits all count. (D1)
- To read origin's latest tip, start fetches origin's default branch without moving any local ref, within 20 seconds. (D5)
- The relation judge is not called on a merged branch, so no paid call happens.
- On a merged branch, `worktree.mode` `off` and `ask` hand off as `reuse` does. `new` still makes a new worktree. (D2, D4)
- From a linked worktree outside OpenChamber, the managed worktree goes beside the main checkout. (D2)
- A merged branch never gets a refusal for being merged. When no worktree can be made, start runs here as new work. With no request, it asks the owner for the next request instead. (D2, D3)
- The `/adlc-next <request>` step skips both worktree questions on a merged branch. (D4)
- Uncommitted changes on a merged branch still refuse with `uncommitted-changes` at `start`, as today.

## Out of scope

- Reading pull request state from GitHub.
- Removing, renaming or rewriting the merged branch.
- New handling for branches with commits added after the merge.
- Runs that are already open on a merged branch.

## Changed tests

- `crates/adlc-core/tests/it/main.rs`: add `mod merged_branch;` for the new test module.

## Outside states

- origin — tip already holds the branch's change: start hands off as new work. Test: `crates/adlc-core/tests/it/merged_branch.rs`
- origin — tip lacks the change, such as an unmerged pull request: start keeps today's path. Test: `crates/adlc-core/tests/it/merged_branch.rs`
- origin — change merged, then reverted: start keeps today's path, because a merge would change files. Test: `crates/adlc-core/tests/it/merged_branch.rs`
- origin — merge would conflict with the tip: start keeps today's path. Test: `crates/adlc-core/tests/it/merged_branch.rs`
- origin — fetch fails or times out: the check uses the local ref and adds no new notice. Test: `crates/adlc-core/tests/it/merged_branch.rs`
- origin — origin has no default branch yet, such as a new empty remote: the check uses the local ref and adds no new notice. Test: `crates/adlc-core/tests/it/merged_branch.rs`
- origin — no remote or no local default-branch ref: today's entry refusals apply before any fetch. Cannot happen: the existing-work entry decision refuses or falls back first.

---

## Appendix

### Changes

- `crates/adlc-core/src/existing_work/merged.rs` (new): `fn merged(repo, default) -> Merged`. It reads the tip with `git ls-remote origin refs/heads/<default>`, the same read as the §9.3 probe. When the clone lacks that commit, it fetches with `git fetch --quiet --no-write-fetch-head --refmap= origin refs/heads/<default>` under `worktree::FETCH_LIMIT`. Then it runs `git merge-tree --write-tree <tip> HEAD`. Merged when the exit is 0 and the tree equals `<tip>^{tree}`. Returns `{merged: bool, tip}`.
- `crates/adlc-core/src/existing_work/local.rs` and its `gather` stay unchanged. `next`, `status`, the adapter's resume text, `dispatch` and the pending question keep calling `gather` as today.
- `crates/adlc-core/src/engine/start.rs`: after `gather` succeeds, start calls `merged`. A merged branch skips `relation::classify` and the pending question. It calls `worktree::hand_off_on(host, cwd, Work::New, mode, text, now)` with `mode` mapped by `worktree::merged_mode` and returns `Engine::decision_reply`.
  - `Decision::Here(_)` with a request: start continues as a normal run with `existing_work = None`, as for `no-existing-work`.
  - `Decision::Here(_)` with no request: reply `ok: true`, no run, `waitingFor: "owner"`, text asking for the next request.
  - With no request, the hand-off text replaces "call start with the request" by "ask the owner for the next request".
- `crates/adlc-core/src/worktree.rs`:
  - `merged_mode(mode)`: `Off` and `Ask` become `Reuse`; `New` and `Reuse` stay.
  - `facts` accepts a linked worktree for a merged branch. `Host::Other` then uses the main checkout, the parent of `common_dir`, for `new_path`.
  - `decide_on` checks `merged` before the `Ask` return and before `about(request)`; merged gives `Work::New` with `merged_mode`.
  - `hand_off_text` and `move_text` take an empty request and then name the owner question instead of `start`.
- `crates/adlc-core/src/engine/adapter.rs`: make `Engine::decision_reply` reachable from `start`. Replies for unmerged branches do not change.
- `docs/contract.md`: §7.1 "New work in a worktree" (merged branch rows, modes, linked worktrees), §7.2 "Existing work: selecting it" (merged branches skip the relation check), §9.3 "A stale default branch at `start`" (the ref-less fetch).

### Implementation choices

- `--refmap=` with an explicit refspec stops Git from moving `refs/remotes/origin/<default>`, so §9.3 "start never moves the run base" holds.
- `git merge-tree --write-tree` needs Git 2.38. The core already requires 2.39.
- The fetch follows the probe's origin rules in §9.3: trusted git, the same pins, and no read for an SSH push URL. It runs only when the clone lacks origin's tip.
- A failed fetch adds no notice. The §9.3 probe already says when origin was not read, and existing replies keep their text.
- The check runs only when `gather` would select existing work, so ordinary starts make no extra fetch.
- Eval mode never moves a run (§7.1), so it takes the run-here path.

### Test plan

Test: `crates/adlc-core/tests/it/merged_branch.rs`. Fixtures reuse the bare-origin pattern of `crates/adlc-core/tests/it/worktree.rs`: push a branch, squash it onto `main` in a second clone, push, and leave the local `refs/remotes/origin/main` stale.

- `a_merged_branch_request_hands_off_as_new_work`: hand-off reply, no run folder, no pending question, no judge call.
- `a_merged_branch_is_found_behind_a_stale_local_ref`: local ref unchanged after start.
- `a_merged_branch_without_a_request_hands_off_and_asks_for_one`.
- `a_merged_branch_with_later_commits_keeps_existing_work`, plus unmerged, reverted and conflicting rows in one table.
- `a_merged_branch_hands_off_in_every_mode`: rows for `off`, `ask` and a linked worktree outside OpenChamber.
- `a_merged_branch_in_openchamber_moves_from_a_linked_worktree`: `OPENCHAMBER_RUNTIME` set, `move.startRef` is `origin/main`.
- `a_merged_branch_command_skips_both_questions`: rows for `reuse` with an unclear request and for `ask`.
- `a_merged_branch_without_a_worktree_runs_here_as_new_work`: rows for eval mode and a blocked worktree folder; run state has no `existingWork`.
- `a_merged_branch_fetch_failure_uses_the_local_ref`: rows for a removed origin path and an empty origin; the reply has no new notice.

CI installs cargo and git. Filters reject `--`.

Unchanged: `crates/adlc-core/tests/it/cli.rs`, `crates/adlc-core/tests/it/existing_work_setup.rs`, `crates/adlc-core/tests/it/existing_work_text.rs`: their `no-existing-work` cases have no commits ahead, an unborn HEAD or only setup changes, so the entry decision refuses before the merged check runs.
Unchanged: `crates/adlc-core/tests/it/existing_work.rs`: its origin is absent or a synthetic GitHub URL that the fetch cannot read, so the check falls back to the local ref. The topic branch adds a commit that the local ref lacks, so no merge is found and replies keep their text.
Unchanged: `crates/adlc-core/tests/it/start_request_relation.rs`, `crates/adlc-core/tests/it/existing_work_regressions.rs`, `crates/adlc-core/tests/it/existing_work_steps.rs`, `crates/adlc-core/tests/it/existing_work_vectors.rs`, `crates/adlc-core/tests/it/run_passes_gate.rs`: their branches are not merged, `gather` and the entry vectors do not change, and a failed fetch adds no notice.
Unchanged: `crates/adlc-core/tests/it/worktree.rs`: its fixture branches are not merged, so `decide_on`, `facts`, the `off`, `ask` and linked-worktree rows, and the `startRef` and `OPENCHAMBER_RUNTIME` replies behave as today; it only lends its fixture pattern.
Unchanged: `crates/adlc-core/tests/it/report.rs`, `crates/adlc-core/tests/it/learn_propose.rs`: they read `OPENCHAMBER_RUNTIME` for the harness line and learn proposals, which the plan does not touch.
Unchanged: `adapters/opencode/test/confirmation-forward.test.mjs`, `crates/adlc-conformance/tests/it/openchamber_approval.rs`, `crates/adlc-core/tests/support/session_discovery.rs`: they cover OpenChamber plan approval and session pages, which the plan does not touch.
Unchanged: `crates/adlc-paths/tests/it/tools.rs`: `OpenChamber_Render` is a tool name in the path rules, unrelated to worktrees.
Unchanged: `crates/adlc-signals/tests/it/vectors.rs`: it calls `remote_decision_reply`, a different function from `Engine::decision_reply`.

### Checks

Check 1: `cargo test --offline -p adlc-core --test it merged_branch::a_merged_branch_request_hands_off_as_new_work`
Check 2: `cargo test --offline -p adlc-core --test it merged_branch::a_merged_branch_is_found_behind_a_stale_local_ref`
Check 3: `cargo test --offline -p adlc-core --test it merged_branch::a_merged_branch_without_a_request_hands_off_and_asks_for_one`
Check 4: `cargo test --offline -p adlc-core --test it merged_branch::a_merged_branch_with_later_commits_keeps_existing_work`
Check 5: `cargo test --offline -p adlc-core --test it merged_branch::a_merged_branch_hands_off_in_every_mode`
Check 6: `cargo test --offline -p adlc-core --test it merged_branch::a_merged_branch_in_openchamber_moves_from_a_linked_worktree`
Check 7: `cargo test --offline -p adlc-core --test it merged_branch::a_merged_branch_command_skips_both_questions`
Check 8: `cargo test --offline -p adlc-core --test it merged_branch::a_merged_branch_without_a_worktree_runs_here_as_new_work`
