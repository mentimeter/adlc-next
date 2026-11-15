# Give cause-specific advice when a checked step has no base commit

## Intent

Fix issue #92 so a checked-step refusal gives advice for the operation that failed. Resetting the remote's default-branch reference cannot repair missing shared history.

## Done when

1. With an origin remote but no resolvable origin/HEAD commit, a checked step refuses with the existing `git remote set-head origin --auto` advice; a regression test covers the refusal and recovery.
2. With a resolvable origin/HEAD commit but a failing merge-base against the run head, a checked step refuses with distinct, actionable history-repair advice rather than set-head advice; a regression test covers that distinction and confirms no passing statement is appended.

## Out of scope

- Implementation and test changes outside `crates/adlc-core`; the required run plan files are workflow metadata.
- Contract changes, adapter changes, new dependencies, automatic fetching, or automatic reference repair.
- Changing successful base resolution, behavior without an origin remote, statement contents, or signing rules.

## Behavior

In [`record`](../../../crates/adlc-core/src/statements.rs), retain the failure distinction currently erased by converting reference resolution to an option and filtering it through merge-base. Keep refusal code `evidence` and continue refusing before evidence is recorded.

If resolving `refs/remotes/origin/HEAD^{commit}` fails and origin exists, keep the current set-head next action unchanged. If resolution succeeds but merge-base fails, explain that usable shared history is unavailable. Advise fetching missing history, including `git fetch --unshallow origin` for a shallow clone, and checking that the default branch and run branch share history if fetching does not help. Do not imply that unshallowing repairs genuinely unrelated histories. End the advice by asking the person to retry done after repair.

Use synthetic local repositories in [`run_passes_gate.rs`](../../../crates/adlc-core/tests/run_passes_gate.rs). Preserve or extend `missing_origin_head_refuses_done_with_recovery` rather than weakening it. Add `merge_base_failure_refuses_done_with_history_recovery`, with a valid origin/HEAD and deliberately disconnected history, to exercise the second branch. Assert the refusal code, history-repair next action, absence of set-head advice, unchanged statement chain, and that the checked step remains open. Restore shared history and retry to check recovery if supported by the fixture.

## Appendix

Check 1: `cargo test -p adlc-core --test run_passes_gate missing_origin_head_refuses_done_with_recovery`
Check 2: `cargo test -p adlc-core --test run_passes_gate merge_base_failure_refuses_done_with_history_recovery`

Run the new failing regression before implementation. The existing missing-reference test protects advice that must remain unchanged. After implementation, run `cargo test -p adlc-core`, `cargo fmt --check`, and `cargo clippy -p adlc-core -- -D warnings`.
