# Reviewers through the harness

Issue #200. The rules are in [contract §6](../contract.md#6-steps),
[§7.4](../contract.md#74-handoffs), [§8](../contract.md#8-the-adapter) and
[§13](../contract.md#13-a-runs-state).

A missing provider key must not turn review into an owner-approved skip when the harness can run reviewers.
Keep direct provider calls unchanged. Without a key, dispatch one reviewer at a time in fresh context. This gives
each answer one role, one allowed path and one next action when it is missing or invalid.
Keep the route for the whole round. A failed provider round still needs its key on retry.
If the key cannot be restored, ask the owner to stop the run and start a new one.

Keep the prepared packet in the core state folder, not the branch. Reuse the provider's instructions, rule pack,
deletion rule and size check. The reviewer reads only that packet and writes a strict findings object. The core
validates it with the same parser as provider replies.
Refuse answer files over 64 KiB. Refuse raw or decoded text that the existing secret and diff-copy scrubbers would
change. Scrubbing only the core's copy would leave the unsafe original in the branch. The core does not rewrite
answers; the reviewer must replace and commit them.
Validate the original JSON too, so duplicate fields cannot hide copied text from the parser.

Answers sit flat in the run folder, with the round in the name. Flat JSON files are already exempt run data;
round names prevent an old answer from satisfying a re-review. The main agent commits the answer, never the
reviewer or the core. Scoped commits in review steps also let it commit verifier verdicts and fixes, while
`mayWrite` and frozen paths still apply.
Recheck every answer from the final round tree before accepting the round. Freeze the run's answer files during
verification and fixing, including earlier rounds. A new answering phase may write its current round's answer.

The core records the mapped gateway model for each issued reviewer dispatch in the run state folder. Without a
mapped model, or without that record on an older run, the result says `unknown` and marks family independence
missing. This keeps keyless review available without claiming that an unmapped model was selected. For mapped
dispatches, the statement records the dispatched model; the core still cannot prove that the harness used it.
Judge and second-opinion harness routes are separate issues.
