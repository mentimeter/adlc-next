# Decision: new work gets a managed worktree, handed off by command

## Context

People who start many runs make a git worktree by hand before each chat. They wait for it, and they lose the request
they already typed. A worktree per run is also heavy in a large repository: each one is a full checkout with its own
build folder.

## Decision

- The core decides where new work runs, in the adapter's `command` operation. The adapter holds no logic.
- New work is a request from a checkout of origin's default branch that is not a linked worktree and has no open run.
  A dirty tree does not matter. Every other request starts where the session is.
- The setting `worktree.mode` chooses `reuse` (the default), `new`, `ask` or `off`. A repository can set the default
  in `.adlc/config.json`. The organisation policy can lock it.
- `reuse` takes an idle managed worktree and checks out the latest origin default branch there, so its build folder
  stays and builds stay incremental. A worktree with changes, untracked files, an open run, unpushed commits or a
  recent hand-off is never taken.
- No harness can move a session to another folder yet. So the reply gives the owner a ready-to-run command that opens
  OpenCode in the worktree with the request carried over.
- `doctor` reports the managed worktrees, their size and the idle ones. Removing them stays a person's action.

## Consequences

- A person starts new work with one command and keeps the typed request.
- Worktrees accumulate until a person removes them. Reuse keeps their number low.
- `ask` starts here until the core can ask the question. Requests to continue a branch from another checkout start
  here too.
- When a harness offers an API to move a session, the adapter can move it in place and the command becomes a
  fallback.

See [the contract](../contract.md#new-work-in-a-worktree) for the exact rules.
