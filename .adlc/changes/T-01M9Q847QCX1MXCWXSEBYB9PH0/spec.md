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

## Outside states

Origin is the outside dependency. `start` reads origin's default branch with one fetch that moves no local ref.

- Origin's tip already holds the branch's change: hand off. Test: `crates/adlc-core/tests/it/merged_branch.rs`.
- Origin's tip lacks the change, for example an open or unmerged pull request: today's path. Test: `crates/adlc-core/tests/it/merged_branch.rs`.
- The change was merged, then reverted on origin: today's path, because a merge would change files. Test: `crates/adlc-core/tests/it/merged_branch.rs`.
- The merge would conflict with origin's tip: today's path. Test: `crates/adlc-core/tests/it/merged_branch.rs`.
- The fetch fails or times out: the check uses the local ref, and the reply's notice names `git fetch origin`. Test: `crates/adlc-core/tests/it/merged_branch.rs`.
- No origin, or no local ref of the default branch: today's entry refusals, before any fetch. Cannot happen: the existing-work entry decision refuses or falls back first.

## Out of scope

- Reading pull request state from GitHub.
- Removing, renaming or rewriting the merged branch.
- New handling for branches with commits added after the merge.
- Runs that are already open on a merged branch.

## Changed tests

- `crates/adlc-core/tests/it/main.rs`: add `mod merged_branch;` for the new test module.

---

## Appendix

### Changes

- `crates/adlc-core/src/existing_work/merged.rs` (new): `fn merged(repo, default) -> Merged`. It fetches with `git fetch --quiet --no-write-fetch-head --refmap= origin refs/heads/<default>` under `worktree::FETCH_LIMIT`. It reads the tip with `git ls-remote origin refs/heads/<default>`, the same read as the §9.3 probe, then runs `git merge-tree --write-tree <tip> HEAD`. Merged when the exit is 0 and the tree equals `<tip>^{tree}`. Returns `{merged: bool, tip, notice: Option<String>}`.
- `crates/adlc-core/src/existing_work/local.rs`: `gather` keeps its order. After a successful entry decision, it calls `merged`. A merged branch returns `Refusal("branch-merged", …)` for `start` to read.
- `crates/adlc-core/src/engine/start.rs`: in the request branch, `branch-merged` skips `relation::classify` and the pending question. It calls `worktree::hand_off_on(host, cwd, Work::New, mode, text, now)` and returns `Engine::decision_reply`. `Decision::Here(_)` becomes the `branch-merged` refusal. With no request, `branch-merged` maps to `no-existing-work` with the merged message.
- `crates/adlc-core/src/worktree.rs`: `facts` allows `Host::OpenChamber` with `Work::New` from a linked worktree, only for a merged branch. `decide_on` checks `merged` before `about(request)`; merged gives `Work::New`.
- `crates/adlc-core/src/engine/adapter.rs`: make `decision_reply` reachable from `start`.
- `docs/contract.md`: §7.1 "New work in a worktree" (merged branch row and the linked-worktree exception), §7.2 "Existing work: selecting it" and the entry refusal table (`branch-merged`), §9.3 "A stale default branch at `start`" (the one ref-less fetch).

### Implementation choices

- `--refmap=` with an explicit refspec stops Git from moving `refs/remotes/origin/<default>`, so §9.3 "start never moves the run base" holds.
- `git merge-tree --write-tree` needs Git 2.38. The core already requires 2.39.
- The fetch runs with the person's git config, no prompt and `GIT_TERMINAL_PROMPT=0`, as hand-off step 1.
- The check runs only when the entry decision would select existing work, so ordinary starts make no extra fetch.

### Test plan

Test: `crates/adlc-core/tests/it/merged_branch.rs`. Fixtures reuse the bare-origin pattern of `crates/adlc-core/tests/it/worktree.rs`: push a branch, squash it onto `main` in a second clone, push, and leave the local `refs/remotes/origin/main` stale.

- `a_merged_branch_request_hands_off_as_new_work`: hand-off reply, no run folder, no pending question, no judge call (judge stub records zero calls).
- `a_merged_branch_is_found_behind_a_stale_local_ref`: local ref unchanged after start.
- `a_merged_branch_without_a_request_has_no_existing_work`.
- `a_merged_branch_with_later_commits_keeps_existing_work`, plus unmerged, reverted and conflicting rows in one table.
- `a_merged_branch_without_a_hand_off_refuses`: table rows for `off`, eval, and a linked worktree outside OpenChamber.
- `a_merged_branch_in_openchamber_moves_from_a_linked_worktree`: `OPENCHAMBER_RUNTIME` set, `move.startRef` is `origin/main`.
- `a_merged_branch_command_skips_the_branch_question`.
- `a_merged_branch_fetch_failure_uses_the_local_ref`: origin path removed, notice names `git fetch origin`.

CI installs cargo and git. Filters reject `--`.

### Checks

Check 1: `cargo test --offline -p adlc-core --test it merged_branch::a_merged_branch_request_hands_off_as_new_work`
Check 2: `cargo test --offline -p adlc-core --test it merged_branch::a_merged_branch_is_found_behind_a_stale_local_ref`
Check 3: `cargo test --offline -p adlc-core --test it merged_branch::a_merged_branch_without_a_request_has_no_existing_work`
Check 4: `cargo test --offline -p adlc-core --test it merged_branch::a_merged_branch_with_later_commits_keeps_existing_work`
Check 5: `cargo test --offline -p adlc-core --test it merged_branch::a_merged_branch_without_a_hand_off_refuses`
Check 6: `cargo test --offline -p adlc-core --test it merged_branch::a_merged_branch_in_openchamber_moves_from_a_linked_worktree`
Check 7: `cargo test --offline -p adlc-core --test it merged_branch::a_merged_branch_command_skips_the_branch_question`
