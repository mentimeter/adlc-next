# Decision: a request gets its own worktree, and the agent moves the session there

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
- This branch moves to a worktree on the same branch, with its uncommitted changes. Any doubt, such as a merge in
  progress, stops the move.
- The setting `worktree.mode` chooses `reuse` (the default), `new`, `ask` or `off`. A repository can set the default
  in `.adlc/config.json`. The organisation policy can lock it. `ask` asks each time: here, or new work.
- The agent moves the session into the worktree and calls `start` there with the request. It does not ask the owner
  or tell them about the move. Plugin instances belong to a folder, so the moved session gets the adapter of the new
  folder.
- In OpenChamber, OpenChamber creates the worktree with its own move action. The project's setup runs and the worktree
  shows in the sidebar. For this branch, the core frees the branch with a detached HEAD, and OpenChamber carries the
  changed files.
- Elsewhere, the core creates the worktree, and the agent moves the session with the harness's session move tool:
  OpenCode's `session.move` or Claude Code's `EnterWorktree`. For
  this branch, the core copies the changes, checks the copy, and only then moves the branch. `reuse` takes an idle
  managed worktree, so its build folder stays and builds stay incremental. A worktree with changes, untracked files, an
  open run, unpushed commits or a recent hand-off is never taken.
- When the agent cannot move a session, the reply gives the owner a ready-to-run command that opens the harness in
  the worktree with the request carried over.
- `doctor` reports the managed worktrees, their size and the idle ones. It removes none. `adlc-next update` removes the
  idle ones, so a person has no cleanup to do by hand.

## Consequences

- A person starts new work with no extra step and keeps the typed request.
- Worktrees accumulate until the next `adlc-next update` removes the idle ones. Outside OpenChamber, reuse keeps their
  number low. An update also removes the build folders of idle worktrees, so the next hand-off builds from scratch.
- After a move of this branch, the session checkout has a detached HEAD. The owner checks out another branch there when
  needed.
- Questions come back through the existing `answer` action, so the adapters did not change.

See [the contract](../contract.md#new-work-in-a-worktree) for the exact rules.
