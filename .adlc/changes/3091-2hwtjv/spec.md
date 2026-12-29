# Order the late-output tests by a hook, not a sleep

## Intent

Two command tests let a fixture `sleep` race the real settle time and drain time after a command exits. On a busy machine they can flip. They should pass or fail by the order of events, never by machine speed. This is one class of the tests in [issue #3091](https://github.com/mentimeter/adlc-next/issues/3091).

## Done when

1. A command that exits while a process it left still holds its output reports late output. ADLC reads that output until the process ends, when the drain time has not passed. A fixed clock and a release file decide this, not a `sleep`.
2. A command that leaves a process holding its output past the drain time fails with a message about the held output. ADLC stops that process, so it writes nothing after the release.
3. A command that closes its output when it exits still has no late output.

## Behavior choices

- No new test: the settle time, the drain time and the late-output result stay as they are. Only how the tests control time changes.

## Out of scope

- The other tests in the issue: the slot wait, the stand-in git, the terminal deadline, the login path, the dashboard requests and the liveness marker. Each needs its own design, so later pull requests fix them.
- The Windows path that asks the job object whether a process still holds the output. The two tests run on Unix only, as before.
- A check that the drain ends within a real time. The fixed clock makes real elapsed time meaningless here.

## Changed tests

- `crates/adlc-packs/tests/it/command.rs`: the two sleep-based tests leave this file, because the test hook is only reachable from inside the crate.
- `crates/adlc-packs/src/command/tests.rs`: new module that holds the two tests, rewritten to use the fixed clock, the hook and a release file.

---

## Appendix

### Links

- [`crates/adlc-packs/src/command.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc-packs/src/command.rs#L36-L40): `OUTPUT_SETTLE`; gains a named `OUTPUT_DRAIN` next to it. Changes.
- [`crates/adlc-packs/src/command.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc-packs/src/command.rs#L1173-L1206): the settle loop, the late-output decision and the drain loop in `execute`. Changes: two hook calls and the named drain constant.
- [`crates/adlc-packs/src/command.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc-packs/src/command.rs#L1327-L1334): `hold_timer_until_start_marker`, a model for a test-only hook. Unchanged.
- [`crates/adlc-packs/tests/it/command.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc-packs/tests/it/command.rs#L437-L484): the two sleep-based tests. Changes: removed.
- [`crates/adlc-packs/tests/it/command.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc-packs/tests/it/command.rs#L486-L500): `a_command_that_closes_its_output_at_exit_has_no_late_output`. Unchanged.
- [`crates/adlc-base/src/clock.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc-base/src/clock.rs#L1-L100): the thread-local `Manual` clock with `install` and `advance`. Unchanged.
- [`docs/testing.md`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/docs/testing.md?plain=1#L41-L41): a waiting fixture writes a ready file and waits for a release file. Unchanged.

### Changes

- `crates/adlc-packs/src/command.rs`: names the 500 ms drain `OUTPUT_DRAIN`. Adds a private `AfterExit` enum with `Exited` and `Settled`, and `after_exit(point)`, called after ADLC notes the exit time and after it decides late output. In test builds, `after_exit` calls a thread-local hook that `with_after_exit` installs and clears on drop. In other builds it does nothing. Check 1, Check 2.
- `crates/adlc-packs/src/command/tests.rs`: the late-output test advances the clock by `OUTPUT_SETTLE` at `Exited` and writes the release file at `Settled`. The held-output test holds a FIFO open in a background process, advances the clock by `OUTPUT_SETTLE` and then by `OUTPUT_DRAIN`, and checks that the FIFO reader gets no text after the release. Check 1, Check 2.
- `crates/adlc-packs/tests/it/command.rs`: removes the two sleep-based tests. Check 3.

### Implementation choices

- The branch already holds these tests inline in `crates/adlc-packs/src/command.rs` as `mod after_exit_tests`. The build moves them to `crates/adlc-packs/src/command/tests.rs`, declared as `#[cfg(all(test, unix))] mod tests;`. As a child module it still reaches the private hook through `super::*`.
- The hook and the manual clock are both thread-local. `run` calls `execute` on the calling thread, so both reach it.
- The command limit is 600 s; with the fixed clock no real time reaches it.

### Test plan

- Test: `crates/adlc-packs/src/command/tests.rs` holds `a_process_that_holds_the_output_past_the_settle_time_is_late_output` and `a_command_that_leaves_a_process_holding_its_output_fails`.
- Unchanged: `crates/adlc-packs/tests/it/command.rs`: its other tests, such as `a_command_that_closes_its_output_at_exit_has_no_late_output`, keep their result. Only the two moved tests leave it.
- Unchanged: they hold the word `testing` only for Go's test package, not for this plan:
  - `conformance/packs/go/module/ledger/ledger_test.go`
  - `conformance/packs/go/module/unrelated/unrelated_test.go`
- Unchanged: the other unit modules in `command.rs` and the tests that use the manual clock do not install the hook, so `after_exit` does nothing for them.
- CI runs `cargo clippy -- -D warnings` and `cargo fmt --check`.

### Checks

Check 1: `cargo nextest run -p adlc-packs a_process_that_holds_the_output_past_the_settle_time_is_late_output`
Check 2: `cargo nextest run -p adlc-packs a_command_that_leaves_a_process_holding_its_output_fails`
Check 3: `cargo nextest run -p adlc-packs a_command_that_closes_its_output_at_exit_has_no_late_output`
