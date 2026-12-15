# Decision: review runs one pass and the core's checks prove a fix

## Context

`review` and `second-opinion` ran a loop: reviewers, the verifier, the fixer, then an AI review of the fix's diff, up
to `review.rounds` rounds. At the last round, the run asked the owner `another round` or `stop`. Each fix started
another AI round, and then build, the static checks and mutation ran again.

Published work on review rounds points the other way:

- [More Rounds, More Noise](https://arxiv.org/abs/2603.16244) (T.-E. Song, arXiv:2603.16244, 2026) compares
  single-pass and multi-turn LLM review.
  - Single-pass review (F1 0.376) beat every multi-turn variant (F1 0.263–0.303).
  - More rounds raised recall by 0.08 but gave 62% more false positives (8.5 vs 5.2). Precision fell from 0.30 to
    0.20.
  - Independent parallel reviews beat sequential rounds.
  - The named causes are false-positive pressure (later rounds invent findings once the real ones are gone) and review
    target drift.
  - Its limits: one author, a preprint, LLM reviewers only.
- [MCR-Bench](https://arxiv.org/abs/2608.27442) (Zheng et al., arXiv:2608.27442, 2026) has 2,269 real multi-round
  review tasks. It measures how well LLMs track a defect's state across review rounds, and finds that they often lose
  track.
- [Learnings from building AI agents](https://www.cubic.dev/blog/learnings-from-building-ai-agents) (cubic, company
  blog) reports that small pull requests were flooded with nitpicks and false positives. Specialized agents and a
  filtering step cut false positives by 51% without losing recall. The fix was the review design, not more rounds.

## Decision

- `review` and `second-opinion` run each chosen reviewer once. The verifier confirms or dismisses each finding at
  or above the run's autofix level. The fixer fixes the confirmed findings once. The other findings stay follow-ups.
- No AI reviewer reads the fix. The quick test rerun checks the fix's diff. Then build runs the full `test.command`,
  and the static checks and mutation run again on the fix's lines.
- There is no rounds limit and no `another round` question. `review.rounds` stays a valid key and does not change a
  run.
- A statement whose fix no reviewer read carries the `missingCapabilities` value `fix-review`. The gate accepts it
  and names it in its comment, once. It does not report the fix's test files again as tests changed after
  test-first.
- A reopened round, such as after a feedback round, reviews its new diff once by the same rules.

The exact rules are in [the contract](../contract.md#review-rounds).

## Consequences

- Accepted risk: a fix is proven only by deterministic checks. A fix that passes them can still add a bug that only
  the human pull request review can catch. The `fix-review` mark tells that reader where to look.
- A run is faster: a fix costs one quick test rerun and one pass of build, the static checks and mutation, not
  another AI round.
- The owner no longer decides at a rounds limit. Dismissal handovers still ask the owner.
- The human gate policy and the eval policy no longer answer `another round`. The `reviewDecision` gate stays a valid
  name, but no decision uses it.

## Decision: the `review.autofix` level

### Context

With one pass, the fixer fixed every confirmed medium, high and critical finding, and low findings were never checked
or fixed. People differ on how much fixer churn they want. Teams want a shared default.

The sources above bear on this choice:

- [Learnings from building AI agents](https://www.cubic.dev/blog/learnings-from-building-ai-agents) reports that
  small pull requests were flooded with nitpicks and false positives.
- [More Rounds, More Noise](https://arxiv.org/abs/2603.16244) reports 62% more false positives (8.5 vs 5.2) with more
  rounds.

So this change keeps one pass. A level lets a team keep minor findings out of the fix, or ask for them, without
another round.

### Decision

- A setting `review.autofix` names the lowest severity that the verifier checks and the fixer fixes: `high`, `medium`
  (default) or `low`. Findings below it become follow-ups.
- At `low`, the verifier also checks low findings. A dismissed low finding follows the medium rule: it needs a person
  unless a provider upheld the dismissal.
- The repository's `.adlc/config.json` sets the team default. The personal settings file overrides it. `settings`
  shows the value with its source.
- `start` fixes the level for the run and records it. A run reads the repository default from the run base, so a
  change cannot set its own level. A later change of either setting does not change a running run.
- The `review` and `second-opinion` statements record the level. The gate comment shows it next to the step.
- Eval runs take the level from their `review` policy, so a person's settings never change an eval.

The exact rules are in [the contract](../contract.md#review-rounds).

### Consequences

- Accepted risk: at `high`, medium findings reach the pull request only as follow-ups that no verifier checked. The
  human review must read them. The gate comment names the level, so that reader knows.
- At `low`, a run costs more: the verifier checks more findings, and the fixer changes more code. Each fix still
  needs the core's checks, and no reviewer reads it (the `fix-review` mark).
- The level is a personal choice with a team default. An organisation lock on `review.autofix` only advises
  `settings`, as other locks do: runs do not read it. The gate accepts any level.
- Runs from an older core record no level. They use `medium`, the behavior that they had.
