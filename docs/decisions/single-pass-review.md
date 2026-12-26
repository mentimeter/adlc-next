# Decision: review runs one pass, ADLC's checks prove a fix, and review never blocks the run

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
- The owner no longer decides at a rounds limit.
- The human gate policy and the eval policy no longer answer `another round`. The `reviewDecision` gate stays a valid
  name, but no decision uses it.

## Decision: findings that the run does not fix go to the pull request

Review never stops a run to ask the owner about a finding. The human reviewer of the pull request judges what is left.

- A dismissed finding of any severity no longer hands over to the owner.
- With a provider key, the provider still checks each dismissal. A dismissal that it does not uphold goes to the fixer.
- Each finding that the run does not fix gets a stable id from ADLC's records: `R<n>` for `review`, `S<n>` for
  `second-opinion`. An id never changes and is never given again in the run.
- `status` lists these findings by id in three groups. The pull request description and the finished packet show the Not fixed and Follow-ups findings as short cards, and leave out the Disputed group:

| Group | Holds |
| --- | --- |
| Not fixed | Confirmed findings that the run did not fix. |
| Disputed | Findings that the verifier dismissed, with the verifier's reason. |
| Follow-ups | Findings below the autofix level. |

- The description check refuses a description that leaves out an id. A run with no such finding needs no group.
- The finding text stays reviewer text, marked as data, with the same limits as before.

The exact rules are in [the contract](../contract.md#review-findings-the-run-does-not-fix).

The studies above support this design. More rounds of LLM review add false positives, and LLMs lose track of a
defect's state across rounds. So the run does not reopen a round to settle a disputed finding. It hands the finding,
with the verifier's reason, to one human review of the whole pull request.

## Consequences of this decision

- Accepted risk: without a provider key, no one checks a dismissal before the pull request review. A wrong
  dismissal of a high finding can reach the pull request. The run records and `status` keep it with the verifier's
  reason, so a maintainer can find it. People do not see it on the pull request.
- A run no longer waits mid-review for the owner. The owner's time moves to the pull request review.
- No verdict waits for a person during the run. The `needsPerson` count of a review statement counts only the
  design changes with an accepted witness, which the owner decides on the pull request after the run (contract §6,
  "Review: design changes").
- A person can name a finding by its id, for example to ask for a fix in a later feedback round. The ids stay the
  same across later certificates of the run, so such a request keeps its meaning.
- The Not fixed group has a place for findings that a later rule leaves unfixed, such as a fix that the run reverts.

## Decision: the owner reopens a run for its own review findings

A person who reads the pull request may want a listed finding fixed. A feedback round is the way to change code
after the certificate, so the round takes the run's findings as items.

- `adlc-next feedback` lists each Not fixed and Follow-up finding as an item of kind `finding`, in group
  `run`. The item has the finding's id, severity, path, line, text and short fields.
- The source is ADLC's review records only, never the pull request description. An edited description cannot
  add, change or hide a finding.
- The finding text stays untrusted reviewer text, with the same scrub and limits as other items. A `finding` item has
  no reply draft and no post command.
- The owner picks ids, such as "fix R3 and S1", in chat, on ADLC's confirmation page or with `adlc-next reopen`.
- The owner's pick is the verdict. The picked finding goes to the round's builder without the verifier, also when the
  verifier dismissed it or it is below the autofix level.
- The fix goes through build, the run's checks and one review pass of the new diff.
- A fixed finding leaves its group at the round's certificate. Its id is never given again.
- The `pullRequest.feedbackRounds` limit and the head-moved and closed pull request refusals apply unchanged.

The exact rules are in [the contract](../contract.md#pull-request-a-feedback-round).

The studies above support this design:

- More review rounds add false positives ([More Rounds, More Noise](https://arxiv.org/abs/2603.16244)). So a person,
  not another verifier pass, decides that a disputed finding needs a fix.
- LLMs often lose track of a defect's state across review rounds ([MCR-Bench](https://arxiv.org/abs/2608.27442)). So
  ADLC's records, not a reviewer or the description, keep each finding's id and group.
- The [cubic report](https://www.cubic.dev/blog/learnings-from-building-ai-agents) puts the fix for false positives in
  the review design, not in more rounds. So the round reviews its new diff once.

## Consequences of reopening for findings

- Accepted risk: the owner can pick a finding that the verifier rightly dismissed. The builder then changes code for a
  false claim. The round's checks and its review of the new diff still run, and the human pull request review reads
  the change.
- A finding gets fixed without a new run, and keeps its id in the run's history.
- A run's own findings use the same round, limits and refusals as GitHub feedback. No new route or setting exists.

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
- At `low`, the verifier also checks low findings. A dismissed low finding follows the rule for every dismissal: it
  is disputed, and no person is asked mid-run.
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
  needs ADLC's checks, and no reviewer reads it (the `fix-review` mark).
- The level is a personal choice with a team default. An organisation lock on `review.autofix` only advises
  `settings`, as other locks do: runs do not read it. The gate accepts any level.
- Runs from an older core record no level. They use `medium`, the behavior that they had.

## Decision: ADLC reverts a fix that fails its checks

A fix can still fail the test command, the static checks or mutation after the fixer's last try. ADLC then
reverts the fix. The run does not stop to ask the owner.

- ADLC restores the reviewed tree, the tree before the fix, from its own snapshot commit.
- It restores only the paths that differ from the reviewed tree, outside run data. It never touches run data.
- Each confirmed finding of the fix becomes Not fixed, with the failing check as its reason.
- The step passes on the restored tree. The review statement records the revert with the `missingCapabilities` value
  `fix-reverted`, and the gate comment names it.
- When ADLC cannot restore, for example because a changed path is protected, the run hands over to the owner.
  The question holds the exact restore line.

The exact rules are in [the contract](../contract.md#review-a-fix-that-fails-its-checks).

The studies above support this design too. Another AI round on a failing fix is a later round, and later rounds add
false positives and lose track of a defect's state. The run does not try again. It keeps the reviewed tree, which
already passed every check, and hands the finding to one human review of the pull request.

## Consequences of the revert

- With single-pass review, a failing fix was the last mid-run stop. A run now reaches the pull request with no owner
  question in review, unless a restore cannot happen.
- Accepted risk: a confirmed finding stays in the code. The Not fixed group names it, with the failed check, so the
  pull request reviewer decides.
- The revert costs one more pass of the checks after it: the failing step and the steps after it run again on the
  reviewed tree, and the review step passes once more to record the revert.
- The agent commits the restore with the exact commit line from the refusal. ADLC does not commit for it, so the
  clone's own signing and hooks still apply.

## Decision: one reviewer reads a fix that is not minimal

A fix can itself add a bug, weaken a test or miss part of a finding. The deterministic checks catch some of these,
but not all. Yet another full reviewer round on every fix repeats the false-positive problem above.

- ADLC sizes each fix diff with the same level rules as a request or a feedback round, including carried risks.
- A minimal fix diff (`quick` size, no carried risk) skips the fix review. ADLC records its paths in the
  `fix-paths` evidence with no caveat.
- A larger fix diff, or one with a carried risk, gets one reviewer of only the fix diff against the confirmed
  findings. The review is `cheap` for a `light` fix with no carried risk and no `full` reason, else
  `mid`. Its findings go through the verifier and the fixer, and another fix review follows each code-changing fix.
- A final pass whose findings are only Low goes to the fixer, which fixes only the Low findings it believes and
  leaves the rest. The loop then ends.
- When the reviewer cannot run, the step passes with the old `fix-review` caveat and the `fix-paths` evidence.
- An explicit `models.roles."reviewer.fix"`, or the shared `models.roles.reviewer`, pins one model or strength for
  every fix review.

The exact rules are in [the contract](../contract.md#review-the-fix-review).
