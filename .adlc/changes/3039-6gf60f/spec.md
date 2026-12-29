# Finish a noted failed base run without an owner question

## Intent

When the tests fail on the base commit, ADLC should note the failure, repair it in `build`, run the base check once more and flag it, with no owner question. In a real run with a large nextest log, three gaps stopped that flow and the run asked the owner ([issue #3039](https://github.com/mentimeter/adlc-next/issues/3039)). This change closes the three gaps.

## Done when

1. A nextest log of 1 MiB or more that holds a failed test counts as a red base, and names that test. This holds for a whole log and for a log whose middle ADLC cut.
2. After ADLC notes a failed base run, the `build` check itself lets the run go on. `build` passes, the base check runs once more, and the run opens no takeover question.
3. After a noted failed base run, a blocker report at `build` starts no triage judge and asks the owner nothing, with the default "flag" setting.

## Behavior choices

- A log that holds the whole output, with only the cut-marker line added, is read as one text. The line that the marker splits is joined again.
- A log whose middle ADLC dropped is read part by part. A failed test counts when its failure line is in a kept part. Its test target is known only when the start line of its test binary is also kept.
- The `build` check skips the "no passing base check" refusal only while the run holds an accepted note. Other runs keep that refusal.
- The second base check still decides the result of the base check. This change does not alter that rule.

## Out of scope

- Other readers of large logs, such as per-test results at `build` and the failed-test record.
- Test runners other than nextest. Their reports keep today's reading of the log end.
- The "ask" setting. Its questions stay as they are.
- The issue item that the contract section matches the behavior: it is a doc edit, and docs get no test. The contract update is part of the change.

## Changed tests

- `conformance/vectors/retroactive/base-proof.jsonl`: two new rows with large nextest logs.
- `crates/adlc-packs/tests/it/base_proof.rs`: the row runner reads a large log the way the command log keeps it.
- `crates/adlc/src/engine.rs`: a new row in each of the two named table tests.

---

## Appendix

### Links

- `https://github.com/mentimeter/adlc-next/blob/8d3d4dfbc6e349cdb1b4c08b06fc98b0e6b2e9c9/crates/adlc-packs/src/base_proof.rs#L786-L789`: read, at the run base. `whole_output` is unchanged since that commit.
- `https://github.com/mentimeter/adlc-next/blob/8d3d4dfbc6e349cdb1b4c08b06fc98b0e6b2e9c9/crates/adlc-packs/src/base_proof.rs#L565-L572`: read, at the run base. `reads_test_failure` is unchanged.
- `https://github.com/mentimeter/adlc-next/blob/8d3d4dfbc6e349cdb1b4c08b06fc98b0e6b2e9c9/crates/adlc-packs/src/mutation/test_report.rs#L76`: read, at the run base. `reports_failed_test` knows no nextest summary.
- `https://github.com/mentimeter/adlc-next/blob/8d3d4dfbc6e349cdb1b4c08b06fc98b0e6b2e9c9/crates/adlc/src/build_steps.rs#L1493-L1508`: read, at the run base. The refusal now sits at lines 1626-1641.
- `https://github.com/mentimeter/adlc-next/blob/8d3d4dfbc6e349cdb1b4c08b06fc98b0e6b2e9c9/crates/adlc/src/engine/base_note.rs#L79`: read, at the run base. `settle_base_note` is unchanged.

### Changes

1. **One reader for a base-proof log.** In [`crates/adlc-packs/src/base_proof.rs`](https://github.com/mentimeter/adlc-next/blob/3a06d5c5f1a196dad82913f53ff4fc08a2500a6e/crates/adlc-packs/src/base_proof.rs#L784-L789), `whole_output` stops returning `None` for a log of `command::LOG_BYTES` or more. A shared helper reads the log bytes and gives the text plus whether the middle was dropped. When the part after `command::LOG_CUT_MARKER` is shorter than `LOG_BYTES`, nothing was dropped: the helper removes `"\n{LOG_CUT_MARKER}\n"`, which also rejoins the split line. Otherwise it keeps the two parts apart. `Check 1`.
2. **Nextest failures from the kept parts.** [`reads_test_failure`](https://github.com/mentimeter/adlc-next/blob/3a06d5c5f1a196dad82913f53ff4fc08a2500a6e/crates/adlc-packs/src/base_proof.rs#L560-L572) reads a nextest command from the helper's text. For a log with a dropped middle, a lenient reader in [`crates/adlc-packs/src/nextest.rs`](https://github.com/mentimeter/adlc-next/blob/3a06d5c5f1a196dad82913f53ff4fc08a2500a6e/crates/adlc-packs/src/nextest.rs#L154-L309) collects suite kinds and `"event":"failed"` lines from both parts, without the coherence rules of `parse_output`. `parse_output` itself is unchanged. `Check 1`.
3. **The note names the tests.** [`note_failure`](https://github.com/mentimeter/adlc-next/blob/3a06d5c5f1a196dad82913f53ff4fc08a2500a6e/crates/adlc-packs/src/base_proof.rs#L1950-L1994) reads its output through the same helper, so `crate::failed_tests::names_of` sees the failed tests of a large log. `Check 1`.
4. **The row reader models the cut.** [`read_log`](https://github.com/mentimeter/adlc-next/blob/3a06d5c5f1a196dad82913f53ff4fc08a2500a6e/crates/adlc-packs/src/base_proof.rs#L583-L596) builds the log text the way the command log keeps it (first `LOG_BYTES`, marker, last `LOG_BYTES`) and reads it with the helper, for both `reported_test_failure` and `failed`. So a row reproduces the real run. `Check 1`.
5. **`build` runs after an accepted note.** In [`check_outcome`](https://github.com/mentimeter/adlc-next/blob/3a06d5c5f1a196dad82913f53ff4fc08a2500a6e/crates/adlc/src/build_steps.rs#L1626-L1641), the "no passing base-proof statement" refusal does not apply at `build` when `adlc_packs::base_note::accepted(ctx.state_dir)` is some. `pack.frozen_at` stays `None`. [`settle_base_note`](https://github.com/mentimeter/adlc-next/blob/3a06d5c5f1a196dad82913f53ff4fc08a2500a6e/crates/adlc/src/engine/base_note.rs#L75-L89) then runs after the pass, as today. After it records the statement, `statement_state` finds it, also when it is a flagged `fail`. `Check 2`.
6. **Blocker reports reach the check settler.** With the cause-less refusal gone, a failed `build` check after a note saves a refusal with a check cause. [`done.rs`](https://github.com/mentimeter/adlc-next/blob/3a06d5c5f1a196dad82913f53ff4fc08a2500a6e/crates/adlc/src/engine/done.rs#L1136-L1146) then settles a blocker report through the check rule. If a cause-less refusal can still reach this path at `build` with an accepted note, give it a check cause instead. `Check 3`.
7. **Contract.** [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/3a06d5c5f1a196dad82913f53ff4fc08a2500a6e/docs/contract.md?plain=1#L3983-L4011), "`base-proof`: a failed base run goes on", says that the `build` check runs while the note is accepted, and that a nextest log of 1 MiB or more is read from its kept parts. [Lines 4798-4800](https://github.com/mentimeter/adlc-next/blob/3a06d5c5f1a196dad82913f53ff4fc08a2500a6e/docs/contract.md?plain=1#L4798-L4800) say that base-proof also reads past the marker. No check: docs.

### Implementation choices

- The table test row for gap 2 uses a `build` check that goes through `check_outcome` with the readiness path of the real step, and stubs only the pack work. A full pack build in a temp repository needs a real test command and toolchain. `check_outcome` may become `pub(crate)` for this.
- The gap 3 case is a row in the existing blocker-report test: the `flag` setting with an accepted note before `build`.

### Test plan

- Test: `conformance/vectors/retroactive/base-proof.jsonl`. Add a row like `proof.nextest-failure-before-the-tail` with `padBytes` of about 1,100,000, and a row with about 2,200,000. Both expect `base-proof-base-red` and `failedTests: ["a_failed_test"]` for Run A.
- Test: `crates/adlc-packs/tests/it/base_proof.rs`. `base_proof_vectors_run_in_process` keeps its loop. It needs no change if `read_log` models the cut.
- The unit-test module of the engine (listed under Changed tests): `a_failed_base_run_is_noted_repaired_in_build_and_then_flagged` gets a row whose `build` check runs the `check_outcome` readiness path. It asserts that `build` passes, the second base check runs and no `handover-*` question opens.
- The same module: `a_blocker_report_about_a_failed_check_reuses_the_saved_result_and_dispatches_no_triage` gets a case with an accepted note. It asserts no `judge-dispatch` and no owner question.
- Unchanged: `crates/adlc-next/tests/retroactive/retroactive_steps.rs`: `missing_base_proof_statement_cannot_use_the_freeze_cache_for_build` has no accepted note, so the refusal it expects stays.
- Unchanged: `crates/adlc-packs/tests/it/command.rs`: the command log keeps the same cut and marker; only readers change.
- Unchanged: `crates/adlc-packs/tests/it/main.rs`: it only declares the `base_proof` module.
- Unchanged: `crates/adlc-next/tests/retroactive/retroactive_vectors.rs`: it runs base-proof rows whose logs stay under 1 MiB.
- Unchanged: they name `build_steps` or `engine` as modules, and the readiness rule changes only for a run with an accepted note.
  - `crates/adlc-next/tests/build/build_steps.rs`
  - `crates/adlc-next/tests/build/main.rs`
  - `crates/adlc-next/tests/build/test_command.rs`
  - `crates/adlc-next/tests/build/test_first_packs.rs`
  - `crates/adlc-next/tests/cli/adapter_ops.rs`
  - `crates/adlc-next/tests/lifecycle/no_checkout.rs`
  - `crates/adlc-next/tests/lifecycle/step_table_vectors.rs`
  - `crates/adlc-next/tests/signals/signals.rs`
- CI runs `cargo fmt` and `cargo clippy -- -D warnings`.

### Checks

Check 1: `cargo nextest run -p adlc-packs base_proof_vectors_run_in_process`
Check 2: `cargo nextest run -p adlc a_failed_base_run_is_noted_repaired_in_build_and_then_flagged`
Check 3: `cargo nextest run -p adlc a_blocker_report_about_a_failed_check_reuses_the_saved_result_and_dispatches_no_triage`
