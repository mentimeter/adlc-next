# Remove the machine-wide lock so parallel runs check at the same time

## Intent

Runs in different sessions and repositories run their builds, test suites and mutation at the same time, with no wait for each other ([#1731](https://github.com/mentimeter/adlc-next/issues/1731)).

- One run's 44-minute mutation made another run's two 23-second checks wait 41 minutes.
- The lock did not protect the computer. The holding run still used every core.
- adlc-next cannot see other work on the computer. The operating system and the harness manage machine load.
- A build time limit now goes to the owner instead of costing a try, so the lock's first reason is gone.

Boundary: only the shared wait between runs goes; each run's own checks do not change.

## Done when

1. Two runs in different checkouts run their `build` checks at the same time, and both pass.
2. A heavy step answers without a wait while another process holds the old lock file.
3. A check that drives a nested `adlc-next serve` still gets that nested answer within a minute.
4. `doctor --run-base-tests` runs at once while another process holds the old lock file, and prints no wait line.
5. `doctor` prints no `machine-lock` line and does not follow a link at the old lock file path.
6. The dashboard shows a run with an old wait note as working, with no wait on its row.
7. `stats` still reads old run logs that hold a `machine-wait` phase.
8. `status` still reports `machineWaitMs` from old run logs and keeps that wait out of core time.

## Behavior choices

- The lock is deleted outright, with no setting to turn it back on: runs never wait for each other. (D1)
- Heavy checks run at the same time across runs: `test-first`, `base-proof`, `build`, `mutation` and `doctor --run-base-tests`.
- `done` never refuses with `machine-busy`. Its work frame no longer carries `waitsFor`.
- `doctor` no longer prints a `machine-lock` line. `doctor --run-base-tests` no longer prints a wait line.
- The dashboard row no longer has `machineWait`. A wait note that an older core left is ignored.
- `status` keeps `machineWaitMs` and `stats` keeps reading old logs. New runs record no wait, so new steps show 0.
- Commands that the core starts no longer get `ADLC_NEXT_MACHINE_LOCK`.
- This core ignores the old lock file that an older core can still hold.
- `build` always runs its quick static checks beside its tests.

## Out of scope

- A pool of several slots, or a reader and writer lock, in place of the single lock.
- A lower priority for mutation while a build runs.
- Faster mutation, tracked in #1730.
- Serve time-out reports in OpenCode, tracked in #1732.

## Changed tests

- `crates/adlc-core/tests/it/build_steps.rs`: replace two lock tests with the new tests; rename the nested-serve test.
- `crates/adlc-core/tests/it/doctor.rs`: the lock warning test now expects no lock line; add the base-tests test.
- `crates/adlc-core/tests/it/dashboard.rs`: the wait test now expects nothing from an old note.
- `crates/adlc-core/tests/it/dashboard_live.rs`: drop the removed row field.
- `crates/adlc-core/tests/it/dashboard_render.rs`: drop the removed row field.
- `crates/adlc-core/tests/it/existing_work.rs`: rename the read-only lock test.
- `crates/adlc-core/tests/it/run_passes_gate.rs`: drop the private `TMPDIR` that kept the lock away.
- `crates/adlc-packs/tests/it/base_proof.rs`: delete the lock variable test.
- `crates/adlc-packs/tests/it/static_overlap.rs`: delete the closed command test.
- `crates/adlc-core/src/machine_lock.rs`: its tests go with the file.
- `crates/adlc-core/src/engine.rs`: delete two lock wait tests; drop the lock folder elsewhere.
- `crates/adlc-core/src/serve.rs`: delete the wait frame test.
- `crates/adlc-core/src/base_tests.rs`: delete the lock wait test; drop the lock argument elsewhere.
- `crates/adlc-core/src/timing.rs`: delete the wait phase writer test.
- `crates/adlc-packs/src/command.rs`: delete the command gate tests.

---

## Appendix

### Links

- `https://github.com/mentimeter/adlc-next/commit/ac860781c6e2dc730933e757076cdd8fdf797df6`: out of scope. It names the version where the wait was seen; the plan uses the run base.
- `https://github.com/mentimeter/adlc-next/blob/ac860781c6e2dc730933e757076cdd8fdf797df6/crates/adlc-core/src/engine/done.rs#L420-L473`: read in the local checkout at the run base. The same block is at lines 418–473.
- `https://github.com/mentimeter/adlc-next/blob/ac860781c6e2dc730933e757076cdd8fdf797df6/crates/adlc-core/src/base_tests.rs#L479-L482`: read in the local checkout at the run base. The lock call is at lines 461–484.

### Changes

- Delete `crates/adlc-core/src/machine_lock.rs` and `mod machine_lock;` in `crates/adlc-core/src/lib.rs`.
- Move `euid()` into `crates/adlc-core/src/core_scratch.rs`, its only other user. Keep the `SAFETY` comment.
- `crates/adlc-core/src/engine.rs`: remove `machine_lock_dir`, `machine_lock`, `with_machine_lock_dir` and `ReplyBudget::Waiting`, and the `Waiting` arm near line 432.
- `crates/adlc-core/src/engine/done.rs`: remove the `Slot` block. Announce `ReplyBudget::Work(limit)` when `limit` is set. Run `check()` directly in the `check` phase.
- `crates/adlc-core/src/serve.rs`: remove the `ReplyBudget::Waiting` frame with `waitsFor`.
- `crates/adlc-core/src/base_tests.rs`: remove `locks` from `doctor` and `doctor_with_limit`, and the `acquire` block.
- `crates/adlc-core/src/doctor.rs`: remove the `machine_lock::probe` line.
- `crates/adlc-core/src/dashboard/mod.rs`: remove `Row::machine_wait`, `MachineWait` and the note read.
- `crates/adlc-core/src/timing.rs`: remove `machine_wait()`, `Timing::waited` and the wait subtraction in `phase`. Keep `MACHINE_WAIT` and the log reader, so old logs keep `machineWaitMs` and core time.
- `crates/adlc-packs/src/command.rs`: remove `MACHINE_LOCK_ENV`, `MACHINE_LOCK_HELD`, the `env` call near line 680, and the command gate: `Gate`, `GATE`, `with_commands_closed`, `commands_open`, `gate()` and its callers.
- `crates/adlc-packs/src/steps.rs`: remove the `commands_open` early return in `overlap_checks` and its doc sentence.
- `.github/scripts/test-git-starts.ts`: remove the `PROGRAM_ALLOWED` entry for `machine_lock.rs`.
- `docs/contract.md`:
  - §6 doctor base tests (near line 2340): drop the lock sentence.
  - §7.1 dashboard (near line 7290): drop `machineWait`.
  - §7.2 status timing (near lines 7920–7927) and the stats table (near lines 6436, 6448): `machine-wait` appears only in logs of older cores.
  - §7.3 reply limits (near line 11058): drop the `waitsFor` frame.
  - Orphaned serve processes (near line 12998): drop "after the `machine-lock` line".
  - §11.1 static checks beside tests (near line 18598): drop the closed-starts sentence.
  - §13 (near lines 20677–20708): replace the lock rules with one rule. adlc-next does not serialize heavy steps across runs; the operating system and the harness own concurrency limits. Drop the holder-note sentence near line 20776.
  - Timing in the log (near lines 21081–21084): `machine-wait` is a phase that only older cores wrote.
- `docs/troubleshooting.md`: remove the `machine-lock: warning:` row.

### Implementation choices

- All heavy steps passed through the one deleted gate in `done.rs`. So the parallel `build` test also covers `test-first`, `base-proof` and `mutation`.
- The parallel test uses a meeting point, not timing. Each run's check writes its own marker, then waits up to 60 s for the other run's marker. With a shared lock, the first run never sees the second marker and fails.
- The old-lock-file tests hold `adlc-next-heavy-step-<uid>.lock` in a private `TMPDIR`. That is the file that an older core in another session can still hold.
- `machineWaitMs` stays in `status` so old run logs read the same. `human_output.rs` keeps its label.
- The command gate existed only for the lock. With no caller in production, it goes too.
- `libc` stays: `core_scratch.rs` still calls `geteuid`.

### Test plan

Test: `crates/adlc-core/tests/it/build_steps.rs`
- `two_runs_run_their_build_checks_at_the_same_time` (unix): two `Scenario`s, each at `build` with Check 1 a meeting-point script. Both `done` calls run on separate threads, and both reply `static-checks`.
- `a_held_old_lock_file_does_not_delay_a_heavy_step` (unix): one table row for `test-first` (the `not-ready` refusal) and one for `build` (a pass). Each row holds the old lock file in a private `TMPDIR` and asks with a short time-out.
- `a_serve_driven_check_gets_its_nested_answer` (unix): the renamed nested-serve test.

Test: `crates/adlc-core/tests/it/doctor.rs`
- `base_tests_run_while_the_old_lock_file_is_held` (unix): a committed `.adlc/config.json` with a quick test command, the old lock file held, `doctor --run-base-tests` passes with no `waiting` line.
- `doctor_ignores_the_old_machine_lock_files` (unix): a link at the old lock path, no `machine-lock` line, the link target not created.

Test: `crates/adlc-core/tests/it/dashboard.rs`
- `a_leftover_machine_wait_note_adds_nothing_to_the_row`: a fresh `machine-wait.json` note, the row is `working` with no `machineWait`.

Unchanged: `crates/adlc-core/tests/it/learn.rs`: `stats_vectors_pass` reads the `machine-wait` rows in `conformance/vectors/run-state/stats.jsonl` as today.
Unchanged: `crates/adlc-core/src/timing.rs`: `the_machine_lock_wait_is_not_core_time` reads an old log line as today.
Unchanged: `crates/adlc-packs/src/test_targets.rs`: `machine_lock::tests::free` is sample text for test-name parsing, not a real test.
Unchanged: `crates/adlc-core/src/human_output.rs`: the `machineWaitMs` label stays for old logs.
Unchanged: `conformance/vectors/run-state/stats.jsonl`: old log lines stay readable with no edit.
Unchanged: `.github/scripts/test-git-starts.test.ts`: its allow-list test needs each `PROGRAM_ALLOWED` file to exist. Removing the `machine_lock.rs` entry keeps it passing. Its `base_tests.rs` case is an inline source string.
Unchanged: `crates/adlc-core/tests/it/lifecycle.rs`: its timing tests check the `lock`, `check` and `packet` phases and the `status` timing fields. None reads `machine-wait` or `machineWaitMs`. The `check` phase keeps its time.
Unchanged: `crates/adlc-core/tests/it/commit_plan_files.rs`: `timing` appears only in fixture labels.
Unchanged: `crates/adlc-core/tests/it/doctor_checks.rs`: it calls `node_version::base_tests_line`, which the plan does not touch.
Unchanged: `crates/adlc-core/tests/support/builder_session.rs`: `base_tests` there is a local list of fixture files, not the doctor module.
Unchanged: `crates/adlc-core/tests/it/tool_before.rs`: it calls `core_scratch::folder`. Moving `euid()` into that file keeps the folder name and owner check as they are.
Unchanged: `adapters/opencode/test/fake-core.mjs`, `adapters/opencode/test/drive.mjs`: they read `replyTimeoutMs` work frames, which stay. No adapter reads `waitsFor`.

CI installs cargo, git and `/bin/sh`. Filters reject `--`.

### Checks

Check 1: `cargo test --offline -p adlc-core --test it build_steps::two_runs_run_their_build_checks_at_the_same_time`
Check 2: `cargo test --offline -p adlc-core --test it build_steps::a_held_old_lock_file_does_not_delay_a_heavy_step`
Check 3: `cargo test --offline -p adlc-core --test it build_steps::a_serve_driven_check_gets_its_nested_answer`
Check 4: `cargo test --offline -p adlc-core --test it doctor::base_tests_run_while_the_old_lock_file_is_held`
Check 5: `cargo test --offline -p adlc-core --test it doctor::doctor_ignores_the_old_machine_lock_files`
Check 6: `cargo test --offline -p adlc-core --test it dashboard::a_leftover_machine_wait_note_adds_nothing_to_the_row`
Check 7: `cargo test --offline -p adlc-core --test it learn::stats_vectors_pass`
Check 8: `cargo test --offline -p adlc-core --lib timing::tests::the_machine_lock_wait_is_not_core_time`
