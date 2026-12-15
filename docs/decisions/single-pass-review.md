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

- `review` and `second-opinion` run each chosen reviewer once. The verifier confirms or dismisses each medium or
  higher finding. The fixer fixes the confirmed findings once. Low findings stay follow-ups.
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
