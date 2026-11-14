# Reviewers through the harness

Issue #200. The rules are in [contract §6](../contract.md#6-steps),
[§7.4](../contract.md#74-handoffs), [§8](../contract.md#8-the-adapter) and
[§13](../contract.md#13-a-runs-state).

A missing provider key must not turn review into an owner-approved skip when the harness can run reviewers.
Keep direct provider calls unchanged. Without a key, dispatch one reviewer at a time in fresh context. This gives
each answer one role, one allowed path and one next action when it is missing or invalid.
Keep the route for the whole round. A failed provider round still needs its key on retry.

Keep the prepared packet in the core state folder, not the branch. Reuse the provider's instructions, rule pack,
deletion rule and size check. The reviewer reads only that packet and writes a strict findings object. The core
validates it with the same parser as provider replies.

Answers sit flat in the run folder, with the round in the name. Flat JSON files are already exempt run data;
round names prevent an old answer from satisfying a re-review. The main agent commits the answer, never the
reviewer or the core. Scoped commits in review steps also let it commit verifier verdicts and fixes, while
`mayWrite` and frozen paths still apply.

The statement records the resolved reviewer model and any missing family independence. The core cannot prove
that the harness used that model. Judge and second-opinion harness routes are separate issues.
