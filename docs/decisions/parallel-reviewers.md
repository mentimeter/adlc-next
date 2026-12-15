# Decision: keyless reviewers answer in parallel

## Context

Without an AI Gateway key, `review` dispatched one fresh-context `reviewer.<id>` subagent at a time
([contract §6, "Review: routes for reviewers"](../contract.md#review-routes-for-reviewers)). The review then took as
long as all its reviewers together, and the agent called `done` once for each reviewer. With a key, reviewers already
ran in parallel through the provider.

Research on LLM code review supports independent reviews over sequential ones:

- Song, [*More Rounds, More Noise: Why Multi-Turn Review Fails to Improve Cross-Context
  Verification*](https://arxiv.org/abs/2603.16244) (arXiv:2603.16244, 2026), finds that independent parallel reviews
  beat sequential rounds. Single-pass review (F1 0.376) beat every multi-turn variant (F1 0.263–0.303). More rounds
  raised recall by 0.08 but gave 62% more false positives (8.5 against 5.2), and precision fell from 0.30 to 0.20.
  The named causes are false-positive pressure, where later rounds invent findings once the real ones are gone, and
  review target drift. Its limits: one author, a preprint, and LLM reviewers only.
- Zheng et al., [*From Static to Dynamic: Benchmarking Real-World Code Review with
  MCR-Bench*](https://arxiv.org/abs/2608.27442) (arXiv:2608.27442, 2026), has 2,269 real multi-round review tasks. It
  measures how well LLMs track a defect's state across review rounds, and finds that they often lose track.
- cubic, [*Learnings from building AI agents*](https://www.cubic.dev/blog/learnings-from-building-ai-agents) (company
  blog), reports that small pull requests were flooded with nitpicks and false positives. Specialized agents and a
  filtering step cut false positives by 51% without a loss of recall. The fix was the review design, not more rounds.

## Decision

- While a keyless round waits for more than one reviewer, the step packet names all of them in `dispatches`
  ([contract §7.2, "Packet field: `dispatches`"](../contract.md#packet-field-dispatches)). The agent dispatches them in
  parallel, each with its own packet. `mayWrite` lists every answer path.
- `done` takes the answers only when every waiting reviewer has a valid answer on disk, in any order. A missing,
  invalid or unproven answer refuses and takes none. The refusal names each such reviewer, and the next action
  dispatches only those.
- A set where answers are only missing is a wait, not an error. Like a wait for the verifier, the first 10 waits at
  the step add no try. An invalid or unproven answer spends a try.
- Where the harness reports `toolHook` and `subagents`, each reviewer still needs its own allowed subagent call. A call
  counts for the reviewer whose packet file it names, else for the first waiting reviewer without a call. Parallel
  calls count the same as serial calls.
- The path guard does not change. An answer from a reviewer that the round does not wait for is a file outside the
  reviewer answers.

## Consequences

- A keyless review takes about as long as its slowest reviewer, and the agent calls `done` once for the round.
- A partial set of answers moves the review state nowhere. Answers that were valid stay on disk and count when the
  last reviewer answers.
- The turn-end wait record still follows one dispatch. The first reviewer that returns ends the wait while others may
  still run. A `done` call then names the reviewers that still run, and the agent waits for them or dispatches them
  again. That early `done` adds no try for the first 10 waits.
- The subagent-call proof shows that a call was made for each reviewer. It does not show which subagent wrote which
  answer, as before.
