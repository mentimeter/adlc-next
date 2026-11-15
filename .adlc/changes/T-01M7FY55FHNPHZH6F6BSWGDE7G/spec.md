# Remove the run directory when start fails

## Intent

Fix issue #47. Today `start` only removes the new run directory when `packet` refuses. Any later or earlier failure after `new_run_dir` leaves a partial run directory behind. A failed `start` should leave no trace in `.git/adlc-next/runs`.

## Done when

1. On unix, when the new run directory cannot be written, `start` refuses and `.git/adlc-next/runs` has no new entry; a regression test proves it.
2. A successful `start` still keeps its run directory and writes `state.json` as before.

## Out of scope

- Cleaning up runs that were created and later abandoned.
- Changes outside `crates/adlc-core`, contract changes, adapter changes and new dependencies.
- Changing refusal codes, messages or next actions of the steps the guard covers.

## Behavior

In `start` in [`engine.rs`](../../../crates/adlc-core/src/engine.rs), wrap every step after `new_run_dir` in one cleanup-on-error guard: `record_base`, `table.bind`, the `request.txt` write, `signals::start`, `packet` and `persist`. If any of them returns an error, remove the run directory with `remove_dir_all` and return the original refusal. A cleanup failure must not replace the refusal. The current ad hoc removal in the `packet` arm goes away in favor of the single guard. A drop guard that is disarmed on success, or one inner function whose error path cleans up, are both fine.

Add a `#[cfg(unix)]` test named `failed_start_leaves_no_run_directory` in [`adapter_ops.rs`](../../../crates/adlc-core/tests/adapter_ops.rs). It records the entries of `.git/adlc-next/runs` before `start`, makes the new run directory unwritable so a write after `new_run_dir` fails, calls `start`, and asserts a refusal and that the set of entries is unchanged. Use synthetic data only. Restore permissions so the temporary repository can be removed.

## Appendix

Check 1: `cargo test -p adlc-core --test adapter_ops failed_start_leaves_no_run_directory`
Check 2: `cargo test -p adlc-core --test adapter_ops start_records_capabilities`
