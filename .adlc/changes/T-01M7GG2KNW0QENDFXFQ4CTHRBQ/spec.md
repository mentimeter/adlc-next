# Keep reminders from overwriting newer run progress

## Intent

A reminder must not undo progress saved by another process. Preserve the latest run ownership, session history and progress when a reminder arrives during another update.

## Done when

1. A reminder that overlaps a transfer to another session preserves the new owner, session history and saved progress, and does not remind the former owner.
2. Reminders still go only to the current owner while work awaits the agent, with the existing limit of three reminders per step.

## Out of scope

- Changing reminder wording, workflow steps or how ownership transfers.
- Changing adapters, other packages or the run-state format.

---

## Appendix

### Changes

- Update [`turn_ended`](../../../crates/adlc-core/src/engine/adapter.rs) to use the existing run lock and reload state before any eligibility decision or update.
- Add regression coverage inside [`crates/adlc-core`](../../../crates/adlc-core), alongside existing adapter tests where practical.

### Implementation choices

- Use the initial lookup only to identify the run. Acquire `state::lock` for its directory, then call `state::load` and keep the lock alive through `persist`, matching the normal engine request path.
- Recheck current ownership, open status, waiting state, open step and reminder count from the reloaded state. A run that is no longer eligible must not be saved or nudged.
- Reuse existing state and error helpers. Do not add dependencies or change the persistence format.

### Test plan

- Add a deterministic regression named `turn_ended_does_not_undo_concurrent_adoption`. Arrange for the reminder to discover the old state while another writer holds the run lock, save an adoption with a new session-history entry and distinguishable progress under that lock, then release it. Assert the reminder leaves those saved fields intact and returns no nudge for the former owner.
- Synchronize the interleaving explicitly rather than relying on sleeps or repeated racing. Exercise the lock boundary, not just a sequential adoption followed by a reminder.
- Keep existing owner-only, waiting-owner, resumed-session and per-step-limit coverage intact. The request explicitly includes adding the protected regression test; no existing checks or vectors should be weakened.
- The core runs the configured package test command separately.

### Checks

Check 1: `cargo test --offline -p adlc-core turn_ended_does_not_undo_concurrent_adoption`
Check 2: `cargo test --offline -p adlc-core --test adapter_ops turn_ended_`
