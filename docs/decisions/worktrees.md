# Decision: a request gets a managed worktree, handed off by command

## Context

People who start many runs make a git worktree by hand before each chat. They wait for it, and they lose the request
they already typed. A worktree per run is also heavy in a large repository: each one is a full checkout with its own
build folder.

## Decision

- The core decides where a request runs, in the adapter's `command` operation. The adapter holds no logic.
- A request from a main checkout on a branch with no open run can move. A linked worktree, a detached HEAD or a
  repository without origin's default branch starts where the session is.
- From origin's default branch, the request is new work. From another branch, a plain direction says whether it is
  for this branch or new work. Any other request is unclear, and the core asks the owner once: "this branch or new
  work?". The core makes no paid call for this.
- New work gets a worktree at the latest origin default branch. A dirty tree does not matter.
- This branch moves to a worktree on the same branch, with its uncommitted changes. The core copies the changes,
  checks the copy, and only then moves the branch. The session checkout keeps its own copy with a detached HEAD, so no
  work is lost. Any doubt, such as a merge in progress or an untracked file in the way, stops the move.
- The setting `worktree.mode` chooses `reuse` (the default), `new`, `ask` or `off`. A repository can set the default
  in `.adlc/config.json`. The organisation policy can lock it. `ask` asks each time: here, or new work.
- `reuse` takes an idle managed worktree and checks out the latest origin default branch there, so its build folder
  stays and builds stay incremental. A worktree with changes, untracked files, an open run, unpushed commits or a
  recent hand-off is never taken.
- No harness can move a session to another folder yet. So the reply gives the owner a ready-to-run command that opens
  OpenCode in the worktree with the request carried over.
- `doctor` reports the managed worktrees, their size and the idle ones. Removing them stays a person's action.

## Consequences

- A person starts new work with one command and keeps the typed request.
- Worktrees accumulate until a person removes them. Reuse keeps their number low.
- After a move of this branch, the session checkout has a detached HEAD and a second copy of the changes. The owner
  removes that copy when it is no longer needed.
- Questions come back through the existing `answer` action, so the adapters did not change.
- When a harness offers an API to move a session, the adapter can move it in place and the command becomes a
  fallback.

See [the contract](../contract.md#new-work-in-a-worktree) for the exact rules.
