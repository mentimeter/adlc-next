# Decision: the guard keeps a run's records, not the person's machine

## Context

The guard refused ordinary work that the person asked for in chat, also in sessions that no run governed and in other
repositories ([#1588](https://github.com/mentimeter/adlc-next/issues/1588)). It refused any shell line whose write
target used a variable, a search that named a setting key, a branch switch in a repository that tracks
`.claude/settings.json`, a `gh` call after a `cd` into a folder named `adlc-next`, and a plain push of the run branch.
Each refusal told the agent to stop and ask the person to run the command in a terminal.

The guard reads command text, and the agent runs as the same user. So it is not a trust boundary: `node -e` could
already write any of these files. The refusals blocked honest work and did not stop a determined agent. The trust
boundaries are the records that the owner signs: the `by: away` and `by: express` marks, and the gate.

## Decision

- A session that no open run governs gets none of the file and settings refusals: the personal settings file, the
  setting names, Claude Code's config, the adapter files and the core update. The launch-environment check, the
  session-start records and the eval boundary stay, because they protect the core's own records. The signing and
  agent-verb checks keep their own rules.
- A session that a run governs keeps the named-write refusals of those files. A write whose target the guard cannot
  place is left to the open step.
- A setting name counts only in a command that holds the `settings set` verb. A key named as data is not a change.
- In a step that limits its writes, `git push origin HEAD` passes. Every other push form, a force push and a push to
  `refs/adlc/` stay denied.
- The session that started a run is also the person's chat. Work there that touches neither the worktree nor the run's
  records passes in every step: `gh issue create`, `comment` and `edit`, and plain writes in the system temp folder
  outside any checkout and the core's own `adlc-` files. Writes in the worktree, its `.adlc/` files and pushes to
  `refs/adlc/` keep the open step's rules.

## Consequences

- An agent outside a run can turn on away answers, express approval or the end of team review, and can replace the
  installed core or its adapter files. The approval request still marks each away or express decision, and doctor
  reports a broken install.
- Inside a run, an agent can write the personal settings file through a variable. A later change can show such a
  change at approval instead of refusing it: the core can hash the settings and harness config at start.
- A push in the middle of a run starts the workflows that run on a push to the branch.
