# Order racing tests by events, not by real time

## Intent

Some tests let a real time window decide their result. On a busy machine they can flip. Each test should pass or fail by the order of events, never by machine speed. This change fixes every test in [issue #3091](https://github.com/mentimeter/adlc-next/issues/3091).

## Done when

1. Late output after a command exits is read until its process ends, and output held past the drain time fails. The order of events decides both results.
2. A command that closes its output when it exits still has no late output.
3. Heavy checks take turns for slots, and each check that had to wait shows as waiting. A release file ends each check.
4. The Git deadline stops a stand-in Git only after it started. A Git that exits with an error and then stalls while it reads input still fails with a timeout.
5. A program that answers its input is not stopped at the terminal deadline. A program that waits for input still fails at it.
6. A login shell with startup noise still gives its PATH. A shell that hangs still gives none.
7. A mutant that the time budget cuts first gets the full time that is left.
8. The token lookup time limit still stops a child process that keeps the output open.
9. The running marker shows its step and its contact details as long as its guard lives.
10. The dashboard reads sessions, activity and the password from a server that answers. A slow or quiet server still gives no data.

## Behavior choices

- No new test: the product time limits stay as they are. Only how the tests control time changes.

## Out of scope

- Different product time limits.
- The Windows checks for a process that holds the output. These tests stay Unix only.

## Changed tests

- `crates/adlc-packs/src/command/tests.rs`: holds the two late-output tests.
- `crates/adlc-packs/tests/it/command.rs`: the two sleep-based tests leave it.
- `crates/adlc-packs/src/command/slots.rs`: release file instead of `sleep`.
- `crates/adlc-evidence/src/git_deadline_tests.rs`: manual clock, advanced after a ready signal.
- `crates/adlc-conformance/tests/it/terminal.rs`: a deadline for each row.
- `crates/adlc-ticket/src/program.rs`: a time limit for each row.
- `crates/adlc-mutator/tests/it/run_loop.rs`: manual clock.
- `crates/adlc/src/github_token.rs`: manual clock and a ready file.
- `crates/adlc/src/done_running.rs`: passes a long test deadline to its child processes.
- `crates/adlc-next/tests/dashboard/dashboard.rs`: long limits where the server answers.

---

## Appendix

### Links

- [`crates/adlc-packs/src/command.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc-packs/src/command.rs#L1173-L1206): settle and drain in `execute`. Changes: two hook calls, named `OUTPUT_DRAIN`.
- [`crates/adlc-packs/src/command.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc-packs/src/command.rs#L1327-L1334): `hold_timer_until_start_marker`, model for a test hook. Unchanged.
- [`crates/adlc-packs/tests/it/command.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc-packs/tests/it/command.rs#L437-L500): the two sleep-based tests (removed) and the closed-output test (unchanged).
- [`crates/adlc-packs/src/command/slots.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc-packs/src/command/slots.rs#L338-L556): `CHECK` fixture and `heavy_checks_take_turns_for_slots`. Changes.
- [`crates/adlc-evidence/src/git_deadline_tests.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc-evidence/src/git_deadline_tests.rs#L64-L209): the `Stop::Deadline` rows and the writer timeout test. Changes.
- [`crates/adlc-conformance/tests/it/terminal.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc-conformance/tests/it/terminal.rs#L14-L57): the shared 1 s deadline. Changes.
- [`crates/adlc-ticket/src/program.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc-ticket/src/program.rs#L428-L497): the login path table with one 2 s limit. Changes.
- [`crates/adlc-mutator/tests/it/run_loop.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc-mutator/tests/it/run_loop.rs#L467-L489): the cut-first test on a real clock. Changes.
- [`crates/adlc/src/github_token.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc/src/github_token.rs#L216-L253): the fixture and the manual-clock model. Changes: the descendant mode.
- [`crates/adlc/src/github_token.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc/src/github_token.rs#L562-L574): `timeout_also_covers_descendants_holding_stdout`. Changes.
- [`crates/adlc/src/done_liveness.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc/src/done_liveness.rs#L265-L275): the 250 ms ready wait in `Liveness::start`. Changes.
- [`crates/adlc/src/done_liveness/loopback.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc/src/done_liveness/loopback.rs#L11-L11): `DEADLINE`. Changes: test-build override.
- [`crates/adlc/src/done_liveness/socket.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc/src/done_liveness/socket.rs#L15-L15): `DEADLINE`. Changes: test-build override.
- [`crates/adlc/src/done_running.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc/src/done_running.rs#L1054-L1100): `the_marker_lives_as_long_as_its_guard` and its child processes. Changes.
- [`crates/adlc/src/dashboard/opencode.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc/src/dashboard/opencode.rs#L16-L17): `REQUEST_TIMEOUT` and `TOTAL_BUDGET`. Changes: read through a fixture-tables seam.
- [`crates/adlc/src/dashboard/opencode.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc/src/dashboard/opencode.rs#L324-L358): `discover_at`, where the budget starts. Changes.
- [`crates/adlc-next/tests/dashboard/dashboard.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc-next/tests/dashboard/dashboard.rs#L1773-L2524): the four `opencode_data` tests and the slow and quiet cases. Changes.
- [`crates/adlc-base/src/clock.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc-base/src/clock.rs#L124-L191): `Manual`, `poll_slice`, `wait_until`. Unchanged.
- [`docs/testing.md`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/docs/testing.md?plain=1#L21-L43): ready and release files, manual clock. Unchanged.

### Changes

- `crates/adlc-packs/src/command.rs`: names the 500 ms drain `OUTPUT_DRAIN`. A private `AfterExit` point (`Exited`, `Settled`) calls a thread-local hook in test builds, and does nothing in other builds. The inline `mod after_exit_tests` moves to `command/tests.rs`. Check 1.
- `crates/adlc-packs/src/command/tests.rs`: manual clock advanced at `Exited`; a release file written at `Settled`, or the clock advanced by `OUTPUT_DRAIN`. The FIFO reader gets no text after the release. Check 1.
- `crates/adlc-packs/tests/it/command.rs`: removes the two sleep-based tests. Check 2.
- `crates/adlc-packs/src/command/slots.rs`: `CHECK` writes `running/$$` and loops until a `release` file exists. The test writes `release` once the expected checks run and the others show their waiting record. `waits` is asserted with `==`. Check 3.
- `crates/adlc-evidence/src/git_deadline_tests.rs`: `Stop::Deadline` rows install `clock::Manual`; a helper thread advances it after `stand_in_ids` sees the stand-in. The writer test writes a pid file, advances the clock after the child is reaped, and waits up to 60 s for `ready` and `done`. Check 4.
- `crates/adlc-conformance/tests/it/terminal.rs`: a deadline column; `answered` uses `TERMINAL_DEADLINE`, the waiting rows keep 1 s. Check 5.
- `crates/adlc-ticket/src/program.rs`: a timeout column; rows that succeed use 60 s, `a shell that hangs` keeps 2 s. The elapsed bound applies only to the hang row. Check 6.
- `crates/adlc-mutator/tests/it/run_loop.rs`: installs a manual clock; asserts the first timeout is exactly 1 s and `timeout_ms == 1000`. Check 7.
- `crates/adlc/src/github_token.rs`: the descendant fixture writes `FIXTURE_START`; the test uses `AdvanceAfter` to move a manual clock by 150 ms. It checks the logical elapsed time and a loose real bound below the descendant's 30 s. Check 8.
- `crates/adlc/src/done_liveness.rs`, `loopback.rs`, `socket.rs`: in test builds, `DEADLINE` and the ready wait read `ADLC_TEST_DONE_LIVENESS_DEADLINE_MS`, like `ADLC_TEST_DONE_SIGNATURE_RECEIVED`. Other builds keep 250 ms. Check 9.
- `crates/adlc/src/done_running.rs`: the test passes a long deadline to its child processes. Check 9.
- `crates/adlc/src/dashboard/opencode.rs`: a `pub` thread-local `with_limits(request, total, f)` behind `fixture-tables`; the constants stay the defaults. Check 10.
- `crates/adlc-next/tests/dashboard/dashboard.rs`: answering parts run inside long limits and a manual clock; the slow and quiet cases keep the default limits. Check 10.

### Implementation choices

- The dashboard tests call the library in process, so a thread-local seam fits better than `ADLC_NEXT_TEST_LIMITS`, which would change every thread.
- The liveness probe runs in child processes, so a thread-local manual clock cannot reach it; an env var read only in test builds can.
- A child module `command/tests.rs` reaches the private hook through `super::*`.

### Test plan

- Test: `crates/adlc-packs/src/command/tests.rs`
- Test: `crates/adlc-conformance/tests/it/terminal.rs`
- Test: `crates/adlc-mutator/tests/it/run_loop.rs`
- Test: `crates/adlc-next/tests/dashboard/dashboard.rs`
- The unit test modules in `slots.rs`, `git_deadline_tests.rs`, `program.rs`, `github_token.rs` and `done_running.rs` change in place; see Changed tests.
- Unchanged: tests that do not install a hook, a test limit or the env var keep the product limits:
  - `crates/adlc-packs/tests/it/command.rs`
  - `crates/adlc/src/done_liveness.rs`
- Unchanged: they hold `testing` only for Go's test package:
  - `conformance/packs/go/module/ledger/ledger_test.go`
  - `conformance/packs/go/module/unrelated/unrelated_test.go`
- Unchanged: their own `CHECK` constant is a different fixture from the one in `slots.rs`:
  - `crates/adlc-gate/tests/it/gate.rs`
  - `crates/adlc-next/tests/lifecycle/typescript_lifecycle.rs`
  - `crates/adlc-packs/tests/it/static_overlap.rs`
  - `crates/adlc-packs/tests/it/steps.rs`
  - `crates/adlc-packs/tests/support/mutation_tool_error_steps.rs`
  - `crates/adlc-packs/tests/support/python_step.rs`
  - `crates/adlc-packs/tests/support/repository_check_step.rs`
- Unchanged: their own `DEADLINE` is a test constant, not the liveness one:
  - `crates/adlc-next/tests/cli/cli.rs`
  - `crates/adlc-next/tests/cli/opencode_lifecycle.rs`
  - `crates/adlc-next/tests/owner/route_pin.rs`
  - `crates/adlc-next/tests/planning/plan_review.rs`
- Unchanged: they call `wait_until`, which the plan reads but does not change:
  - `crates/adlc-next/tests/lifecycle/legacy_relation_budget.rs`
  - `crates/adlc-next/tests/lifecycle/stop.rs`
  - `crates/adlc-next/tests/planning/start_request_relation.rs`
  - `crates/adlc-next/tests/support/mod.rs`
  - `crates/adlc-packs/tests/it/process_groups.rs`
- Unchanged: they use the `adlc-packs` copy of `AdvanceAfter`, which the plan does not change:
  - `crates/adlc-packs/tests/it/base_proof.rs`
  - `crates/adlc-packs/tests/support/advance.rs`
  - `crates/adlc-packs/tests/support/mod.rs`
  - `crates/adlc-packs/tests/support/mutation_step_packs.rs`
  - `crates/adlc-packs/tests/support/mutation_switched_steps.rs`
- CI runs `cargo clippy -- -D warnings` and `cargo fmt --check`.

### Checks

Check 1: `cargo nextest run -p adlc-packs command::tests::`
Check 2: `cargo nextest run -p adlc-packs a_command_that_closes_its_output_at_exit_has_no_late_output`
Check 3: `cargo nextest run -p adlc-packs heavy_checks_take_turns_for_slots`
Check 4: `cargo nextest run -p adlc-evidence git_deadline_tests`
Check 5: `cargo nextest run -p adlc-conformance a_program_that_waits_for_input_fails_at_the_deadline_with_its_output`
Check 6: `cargo nextest run -p adlc-ticket the_login_path_is_the_marked_line_within_the_time_limit`
Check 7: `cargo nextest run -p adlc-mutator a_cut_first_mutant_stays_pending_and_the_next_call_finishes_it`
Check 8: `cargo nextest run -p adlc timeout_also_covers_descendants_holding_stdout`
Check 9: `cargo nextest run -p adlc the_marker_lives_as_long_as_its_guard`
Check 10: `cargo nextest run -p adlc-next --test dashboard opencode_data`
