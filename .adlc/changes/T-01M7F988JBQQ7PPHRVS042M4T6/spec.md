# Give cause-specific advice when a checked step has no base commit

## Intent

Fix issue #92. When a checked step cannot find the commit that the run branch shares with the default branch, it
gives one piece of advice for two different causes. The advice should fit the cause, so that the person can fix it.

## Done when

1. When the repository cannot say which branch is its default, a checked step refuses and keeps today's advice to set the default branch again.
2. When the default branch is known but shares no history with the run branch, a checked step refuses with advice to repair the history, not to set the default branch, and records nothing.

## Behavior choices

- The history advice says to fetch the missing history first, also for a shallow clone, then to check that the two
  branches share history.
- The advice ends by asking the person to retry done after the repair.
- The advice never claims that fetching repairs two histories that are truly unrelated.

## Out of scope

- Fetching or repairing anything automatically.
- What happens when the base resolves, or when there is no origin remote.
- What a statement holds, and how it is signed.

---

## Appendix

### Changes

- [`record`](../../../crates/adlc-core/src/statements.rs) keeps the failure apart instead of turning the reference
  lookup into an option and filtering it through merge-base. The refusal code stays `evidence`, before any evidence is
  recorded.
- A failed `refs/remotes/origin/HEAD^{commit}` with an origin remote keeps the `git remote set-head origin --auto`
  action. A resolved reference with a failed merge-base gets the history action, which names
  `git fetch --unshallow origin`.

### Implementation choices

- No change outside `crates/adlc-core` apart from the run's plan files: no contract or adapter change, and no new
  dependency.

### Test plan

- Synthetic local repositories in [`run_passes_gate.rs`](../../../crates/adlc-core/tests/run_passes_gate.rs).
- Keep or extend `missing_origin_head_refuses_done_with_recovery`; do not weaken it.
- Add `merge_base_failure_refuses_done_with_history_recovery`: a valid origin/HEAD and disconnected history. Assert the
  refusal code, the history action, no set-head advice, an unchanged statement chain, and that the step stays open.
  Restore shared history and retry, if the fixture allows it.
- Run the new regression before the implementation. Afterwards run `cargo test -p adlc-core`, `cargo fmt --check` and
  `cargo clippy -p adlc-core -- -D warnings`.

### Checks

Check 1: `cargo test -p adlc-core --test run_passes_gate missing_origin_head_refuses_done_with_recovery`
Check 2: `cargo test -p adlc-core --test run_passes_gate merge_base_failure_refuses_done_with_history_recovery`
