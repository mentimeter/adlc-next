# Run usage

## Context

The core and the harness make different model calls. A run needs to show where it spent time and money without
counting the same call twice or guessing what the harness did not report.

## Decision

Keep direct calls in `spend.jsonl`. Keep harness usage in a separate `usage.jsonl` in the run folder.
The [OpenCode adapter](../../adapters/opencode/index.ts) sends a `usage` operation with `source`, `semantics`,
`session`, `parentSession`, `dispatch` and `messages`. After a successful session execution it forwards the raw
usage fields of new or changed assistant messages. Rust interprets those fields. The adapter also reports a
subagent dispatch as soon as the tool returns a child session ID.
The dispatch includes the call ID, agent, model, `startedAt` (Unix milliseconds captured in the subagent before-hook)
and SHA-256 of the exact prompt. It does not include the prompt. Older reports can omit `startedAt`.

The [usage reader](../../crates/adlc-models/src/usage.rs) keeps the last line for each source, session and message
ID, or source, session and dispatch call ID. A message is complete when it has a completion time, a finish value or
an error. An error sets `failed` without discarding usage.

Sum `input`, `output`, `reasoning`, `cacheRead` and `cacheWrite` separately. Do not publish a combined token count.
Missing values stay null. Each has an `unknown` reason: `not-exposed`, `message-incomplete` or `zero-cost-reported`.
When a message reports tokens but a zero cost, keep zero as `reportedCostUsd` and leave `costUsd` null.
Keep the direct and harness totals separate. Add only their known costs, and mark that sum complete only when
both parts are complete.

Use session ancestry to find the run. Exclude messages created outside the run. Assign a message to the step
that was open when it started. A holder session has role `main`. One dispatch claims all its session's messages.
For multiple dispatches, use the latest start not after the message, or the earliest start for earlier messages;
when a start is absent, use receipt time. Match a child dispatch to a brief issued in that step by prompt digest,
then by a unique model match. Otherwise report role `unknown` and say why.
A dispatch with no messages still appears with null usage and reason `no-usage-reported`.

In OpenCode V2, input excludes both cache fields. Peak context is the largest single complete message's input
plus cache reads and writes. Count messages strictly above 100,000 and 200,000 tokens, and count missing
measurements separately. We do not assume how reasoning tokens relate to output.

Clip assistant message intervals to the step window and take their union across main and child sessions. A message
interval may include tool runs, so `modelMs` can overstate model time. Subtract it from wall time only when the
intervals are complete and all known dispatches reported usage. Otherwise leave the remainder null with reason
`model-time-partial`. A step with no reported messages has unknown model time with reason `no-messages-reported`.

Show the run, step and role summary in `status`, not `why`. For old runs, a missing `usage.jsonl` means
`not-recorded`; an unreadable file gives `usage: null`. A missing `spend.jsonl` still gives empty direct totals.
The closing statement references a scrubbed copy of the summary as its `usage` evidence entry. Nothing checks yet that the entry's digest resolves to a stored blob.
