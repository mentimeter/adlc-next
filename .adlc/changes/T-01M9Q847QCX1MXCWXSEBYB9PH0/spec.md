# Start a merged branch's request from the latest default branch

## Intent

A request on a branch whose pull request is already merged starts fresh from origin's latest default branch, in a new session, without a question.

- After a squash merge, the branch's commits still look unchecked, so start treats them as existing work.
- The planner then had to ask the owner whether new work belongs to a merged pull request.
- A stale local ref of the default branch hides the merge from the stale-base check.
- The session move hand-off already starts new work from origin's latest default branch.

Boundary: branches that are not merged keep today's behavior.

## Done when

1. `start` with a request on a squash-merged branch replies with the new-work hand-off and creates no run, no existing-work record and no question.
2. `start` with a request finds the merge when the local ref of origin's default branch is older than origin, and the local ref stays where it was.
3. `start` with no request on a merged branch refuses with `no-existing-work`, says the change is already on origin's default branch, and creates no run.
4. A branch that is not merged, or that has new commits after its merge, keeps today's existing-work path and relation question.
5. Where the hand-off is not available, `start` on a merged branch refuses with `branch-merged` and names the commands to start from origin's default branch.
6. In OpenChamber, a merged branch in a linked worktree hands off with a move that starts from origin's default branch.
7. `/adlc-next <request>` on a merged branch hands off as new work without the "this branch or new work" question.

## Behavior choices

- A branch counts as merged when merging it into origin's latest default branch would change no file. Squash, rebase and merge commits all count.
- The relation judge is not called on a merged branch, so no paid call happens.
- The hand-off follows the existing new-work rules: a managed worktree, or an OpenChamber move.
- `branch-merged` is a new refusal code. It fires with `worktree.mode` set to `off`, in eval mode, when the hand-off fails, and in a linked worktree outside OpenChamber.
- The `ask` mode question still applies to the command step, because the owner chose to be asked.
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

- `crates/adlc-core/src/existing_work/merged.rs` (new): `fn merged(repo, default) -> Merged`. It reads the tip with `git ls-remote origin refs/heads/<default>`, the same read as the §9.3 probe. When the clone lacks that commit, it fetches with `git fetch --quiet --no-write-fetch-head --refmap= origin refs/heads/<default>` under `worktree::FETCH_LIMIT`. Then it runs `git merge-tree --write-tree <tip> HEAD`. Merged when the exit is 0 and the tree equals `<tip>^{tree}`. Returns `{merged: bool, tip, notice: Option<String>}`.
- `crates/adlc-core/src/existing_work/local.rs` and its `gather` stay unchanged. `next`, `status`, the adapter's resume text, `dispatch` and the pending question keep calling `gather` as today.
- `crates/adlc-core/src/engine/start.rs`: after `gather` succeeds, start calls `merged`. In the request branch, a merged branch skips `relation::classify` and the pending question. It calls `worktree::hand_off_on(host, cwd, Work::New, mode, text, now)` and returns `Engine::decision_reply`. `Decision::Here(_)` becomes the `branch-merged` refusal. With no request, a merged branch refuses `no-existing-work` with the merged message.
- `crates/adlc-core/src/worktree.rs`: `facts` allows `Host::OpenChamber` with `Work::New` from a linked worktree, only for a merged branch. `decide_on` checks `merged` before `about(request)`; merged gives `Work::New`.
- `crates/adlc-core/src/engine/adapter.rs`: make `Engine::decision_reply` reachable from `start`. Its replies do not change.
- `docs/contract.md`: §7.1 "New work in a worktree" (merged branch row and the linked-worktree exception), §7.2 "Existing work: selecting it" and the entry refusal table (`branch-merged`), §9.3 "A stale default branch at `start`" (the one ref-less fetch).

### Implementation choices

- `--refmap=` with an explicit refspec stops Git from moving `refs/remotes/origin/<default>`, so §9.3 "start never moves the run base" holds.
- `git merge-tree --write-tree` needs Git 2.38. The core already requires 2.39.
- The fetch runs with the person's git config, no prompt and `GIT_TERMINAL_PROMPT=0`, as hand-off step 1.
- The check runs only when `gather` would select existing work, so ordinary starts make no extra fetch.
- The fetch follows the probe's origin rules in §9.3: trusted git, the same pins, and no read for an SSH push URL. It runs only when the clone lacks origin's tip.
- A failed fetch adds no notice. The §9.3 probe already says when origin was not read, and existing replies keep their text.

### Test plan

Test: `crates/adlc-core/tests/it/merged_branch.rs`. Fixtures reuse the bare-origin pattern of `crates/adlc-core/tests/it/worktree.rs`: push a branch, squash it onto `main` in a second clone, push, and leave the local `refs/remotes/origin/main` stale.

- `a_merged_branch_request_hands_off_as_new_work`: hand-off reply, no run folder, no pending question, no judge call (judge stub records zero calls).
- `a_merged_branch_is_found_behind_a_stale_local_ref`: local ref unchanged after start.
- `a_merged_branch_without_a_request_has_no_existing_work`.
- `a_merged_branch_with_later_commits_keeps_existing_work`, plus unmerged, reverted and conflicting rows in one table.
- `a_merged_branch_without_a_hand_off_refuses`: table rows for `off`, eval, and a linked worktree outside OpenChamber.
- `a_merged_branch_in_openchamber_moves_from_a_linked_worktree`: `OPENCHAMBER_RUNTIME` set, `move.startRef` is `origin/main`.
- `a_merged_branch_command_skips_the_branch_question`.
- `a_merged_branch_fetch_failure_uses_the_local_ref`: rows for a removed origin path and an empty origin; the reply has no new notice.

CI installs cargo and git. Filters reject `--`.

Unchanged: `crates/adlc-core/tests/it/cli.rs`, `crates/adlc-core/tests/it/existing_work_setup.rs`, `crates/adlc-core/tests/it/existing_work_text.rs`: their `no-existing-work` cases have no commits ahead, an unborn HEAD or only setup changes, so the entry decision refuses before the merged check runs.
Unchanged: `crates/adlc-core/tests/it/existing_work.rs`: its origin is absent or a synthetic GitHub URL that the fetch cannot read, so the check falls back to the local ref. The topic branch adds a commit that the local ref lacks, so no merge is found and replies keep their text.
Unchanged: `crates/adlc-core/tests/it/start_request_relation.rs`, `crates/adlc-core/tests/it/existing_work_regressions.rs`, `crates/adlc-core/tests/it/existing_work_steps.rs`, `crates/adlc-core/tests/it/existing_work_vectors.rs`, `crates/adlc-core/tests/it/run_passes_gate.rs`: their branches are not merged, `gather` and the entry vectors do not change, and a failed fetch adds no notice.
Unchanged: `crates/adlc-core/tests/it/worktree.rs`: its fixture branches are not merged, so `decide_on`, `facts` and the `startRef` and `OPENCHAMBER_RUNTIME` replies behave as today; it only lends its fixture pattern.
Unchanged: `crates/adlc-core/tests/it/report.rs`, `crates/adlc-core/tests/it/learn_propose.rs`: they read `OPENCHAMBER_RUNTIME` for the harness line and learn proposals, which the plan does not touch.
Unchanged: `adapters/opencode/test/confirmation-forward.test.mjs`, `crates/adlc-conformance/tests/it/openchamber_approval.rs`, `crates/adlc-core/tests/support/session_discovery.rs`: they cover OpenChamber plan approval and session pages, which the plan does not touch.
Unchanged: `crates/adlc-paths/tests/it/tools.rs`: `OpenChamber_Render` is a tool name in the path rules, unrelated to worktrees.
Unchanged: `crates/adlc-signals/tests/it/vectors.rs`: it calls `remote_decision_reply`, a different function from `Engine::decision_reply`.

### Checks

Check 1: `cargo test --offline -p adlc-core --test it merged_branch::a_merged_branch_request_hands_off_as_new_work`
Check 2: `cargo test --offline -p adlc-core --test it merged_branch::a_merged_branch_is_found_behind_a_stale_local_ref`
Check 3: `cargo test --offline -p adlc-core --test it merged_branch::a_merged_branch_without_a_request_has_no_existing_work`
Check 4: `cargo test --offline -p adlc-core --test it merged_branch::a_merged_branch_with_later_commits_keeps_existing_work`
Check 5: `cargo test --offline -p adlc-core --test it merged_branch::a_merged_branch_without_a_hand_off_refuses`
Check 6: `cargo test --offline -p adlc-core --test it merged_branch::a_merged_branch_in_openchamber_moves_from_a_linked_worktree`
Check 7: `cargo test --offline -p adlc-core --test it merged_branch::a_merged_branch_command_skips_the_branch_question`
