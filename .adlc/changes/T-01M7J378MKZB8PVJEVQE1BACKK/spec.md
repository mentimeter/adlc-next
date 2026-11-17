# Remove partial runs when starting fails

## Intent

Starting a change must not leave a partial run behind when it fails. Remove the new run on failure so a retry starts cleanly.

## Done when

1. A refused or failed start leaves no new run behind, including when the new run cannot be written on Unix; an automated test proves this.

## Out of scope

- Removing runs that started successfully and were later abandoned.
- Changing how successful starts work.

---

## Appendix

### Changes

- In [`Engine::start`](../../../crates/adlc-core/src/engine.rs), put every fallible operation after `new_run_dir` under one cleanup-on-error guard.
- Cover base recording, `table.bind`, the optional `request.txt` write, signal setup, packet creation, and `persist`. Remove the packet-only cleanup branch.
- Keep implementation and regression tests inside `crates/adlc-core`. The owner explicitly requested the regression test.

### Implementation choices

- Use one guarded result boundary, such as a closure returning the existing result type followed by cleanup on error. Preserve the original refusal if cleanup also fails, as the existing packet cleanup does.
- Disarm cleanup only after all startup writes, including state and log persistence, succeed. Never remove pre-existing runs or the runs parent directory.
- Use standard-library facilities and existing test fixtures. Do not add dependencies or change the contract.

### Test plan

- Add a Unix-only regression named `start_failure_leaves_no_run_directory` under the core's existing tests.
- Pre-create the writable runs parent, then arrange for the newly created run directory to lack write permission. Keep permission changes isolated in a subprocess or an equivalent fixture; do not change the test runner's process-wide permissions or umask.
- Assert that the write really fails with the expected refusal and that the runs directory has exactly its original entries afterward. Do not treat a failure before run creation as proof of cleanup.
- Keep existing packet-refusal coverage in `invalid_models_config_refuses_start_with_the_fix`, including retries and eventual successful start. Keep successful lifecycle coverage unchanged.
- Exercise the shared cleanup boundary for other post-creation errors where existing fixtures permit deterministic failures, especially persistence after partial state has been written. Restore fixture permissions during teardown.

### Checks

Check 1: `cargo test --offline -p adlc-core start_failure_leaves_no_run_directory`
