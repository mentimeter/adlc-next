# Count only production code for the light level

## Intent

Some runs become `full` only because the level count includes inline Rust test modules and test data. The plan scope check also refuses a new folder and records no counts. This change counts only production code and records why a plan scope failed ([issue #2918](https://github.com/mentimeter/adlc-next/issues/2918)).

## Done when

1. A diff of one production file plus a new file that `test.dataFiles` of the run base matches counts one module. The data file adds no lines. A data file that only the working config lists still counts.
2. A Rust file whose only change is inside its `#[cfg(test)] mod tests` adds no counted lines. A file that ADLC cannot parse counts every changed line.
3. A plan scope with a new file in a new folder of one module stays `light` at plan.
4. A `plan scope` raise records `files` and `modules` in its level change.
5. The gate gives the same level as ADLC for the diffs of outcomes 1, 2 and 3.

## Behavior choices

- Lines only: a file whose only change is inside its test modules adds no lines. It still counts as a file and in its module.
- When either side of a file cannot be parsed, every changed line of that file counts.
- A `plan scope` raise records counts only when each scope entry is a concrete file. A glob or a folder entry records no counts.
- The scope check still refuses a path where an existing part is a file or a link.
- The same count applies to `wide-change` and `wide-change-deep`, and to the counts in the run record.

## Out of scope

- The module rule for a change to a CLI verb, which touches two crates.
- The `wide-change` and `wide-change-deep` limits.
- The `light` line limits, which a separate issue changes.
- The count for a chain without a recorded level, which keeps the old gate rules.

## Changed tests

- `crates/adlc/src/level_history.rs`: the `plan scope` row of `the_cause_of_a_level_change_is_the_first_matching_reason` now expects `files` and `modules`.
- `crates/adlc-gate/src/checks.rs`: in `required_statements_follow_signals_and_the_ticket`, the "missing parent" row now passes. A new row keeps the refusal for a parent that is a file.

---

## Appendix

### Links

- [`crates/adlc-signals/src/steps.rs`](https://github.com/mentimeter/adlc-next/blob/8237dd6189a51186958a9531c2737b0c08f71c2d/crates/adlc-signals/src/steps.rs#L485-L615): `bounded_scope` and `light_fit`. Changes: `bounded_scope` returns its counts.
- [`crates/adlc/src/signals.rs`](https://github.com/mentimeter/adlc-next/blob/8237dd6189a51186958a9531c2737b0c08f71c2d/crates/adlc/src/signals.rs#L213-L326): the scope path check, `light_fit_at`, `loosened_limit`, `wide_signal` and `test_path_matcher`. Changes.
- [`crates/adlc/src/signals.rs`](https://github.com/mentimeter/adlc-next/blob/8237dd6189a51186958a9531c2737b0c08f71c2d/crates/adlc/src/signals.rs#L4886-L4895): sets `scope_failed`. Changes: keeps the scope counts.
- [`crates/adlc/src/level_history.rs`](https://github.com/mentimeter/adlc-next/blob/8237dd6189a51186958a9531c2737b0c08f71c2d/crates/adlc/src/level_history.rs#L107-L121): `Facts`, and [the `plan scope` cause](https://github.com/mentimeter/adlc-next/blob/8237dd6189a51186958a9531c2737b0c08f71c2d/crates/adlc/src/level_history.rs#L297-L299). Changes.
- [`crates/adlc/src/round_scope.rs`](https://github.com/mentimeter/adlc-next/blob/8237dd6189a51186958a9531c2737b0c08f71c2d/crates/adlc/src/round_scope.rs#L961-L970) and [`crates/adlc/src/fix_delta.rs`](https://github.com/mentimeter/adlc-next/blob/8237dd6189a51186958a9531c2737b0c08f71c2d/crates/adlc/src/fix_delta.rs#L69-L77): `bounded_diff` callers. Changes.
- [`crates/adlc-packs/src/test_data.rs`](https://github.com/mentimeter/adlc-next/blob/8237dd6189a51186958a9531c2737b0c08f71c2d/crates/adlc-packs/src/test_data.rs#L1-L60): `TestData`. Changes: adds the counted diff.
- [`crates/adlc-packs/src/test_modules.rs`](https://github.com/mentimeter/adlc-next/blob/8237dd6189a51186958a9531c2737b0c08f71c2d/crates/adlc-packs/src/test_modules.rs#L241-L256): `find`. Unchanged; read.
- [`crates/adlc-gate/src/checks.rs`](https://github.com/mentimeter/adlc-next/blob/8237dd6189a51186958a9531c2737b0c08f71c2d/crates/adlc-gate/src/checks.rs#L290-L321): `diff_signals_for`; [`scope_tree_file`](https://github.com/mentimeter/adlc-next/blob/8237dd6189a51186958a9531c2737b0c08f71c2d/crates/adlc-gate/src/checks.rs#L374-L406); [`bounded_history`](https://github.com/mentimeter/adlc-next/blob/8237dd6189a51186958a9531c2737b0c08f71c2d/crates/adlc-gate/src/checks.rs#L565-L614); [`historical_deep`](https://github.com/mentimeter/adlc-next/blob/8237dd6189a51186958a9531c2737b0c08f71c2d/crates/adlc-gate/src/checks.rs#L668-L710); [`wide_test`](https://github.com/mentimeter/adlc-next/blob/8237dd6189a51186958a9531c2737b0c08f71c2d/crates/adlc-gate/src/checks.rs#L1097-L1101). Changes.
- [`crates/adlc-gate/src/round_scope.rs`](https://github.com/mentimeter/adlc-next/blob/8237dd6189a51186958a9531c2737b0c08f71c2d/crates/adlc-gate/src/round_scope.rs#L246-L270): round `wide_signals`. Changes.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/8237dd6189a51186958a9531c2737b0c08f71c2d/docs/contract.md?plain=1#L2371-L2378) "Run levels", [the `wide-change` count](https://github.com/mentimeter/adlc-next/blob/8237dd6189a51186958a9531c2737b0c08f71c2d/docs/contract.md?plain=1#L2571-L2588) and [Level in the record](https://github.com/mentimeter/adlc-next/blob/8237dd6189a51186958a9531c2737b0c08f71c2d/docs/contract.md?plain=1#L17078-L17086). Changes.

### Changes

- `crates/adlc-packs/src/test_data.rs`: a counted-diff function takes a diff and the `TestData` of the run base. It drops each file that the test data covers. For a file that a `testModules` rule covers, it removes the module spans from both sides. A side that does not parse keeps the whole file. Check 1, Check 2.
- `crates/adlc/src/signals.rs`: `light_fit_at`, `loosened_limit` and `wide_signal` count the counted diff, with `TestData::at_base` of the run base. The scope check uses the test data of the run base. It accepts a missing parent folder when each existing part is a folder. Check 1, Check 3.
- `crates/adlc-signals/src/steps.rs`: `bounded_scope` returns its counts beside the result. Check 4.
- `crates/adlc/src/level_history.rs`: `Facts` holds the scope counts. The `plan scope` cause writes `files` and `modules`. Check 4.
- `crates/adlc/src/round_scope.rs`, `crates/adlc/src/fix_delta.rs`: `bounded_diff` takes the counted diff. Check 1.
- `crates/adlc-gate/src/checks.rs`, `crates/adlc-gate/src/round_scope.rs`: every non-legacy count takes the counted diff with `policy.test_data`. `scope_tree_file` accepts parts absent at base and head. Check 5.
- `docs/contract.md`: the `wide-change` count leaves out the run base's test data and inline test module lines. "Run levels" allows a new folder. The record table lists counts for `plan scope`. No check: docs.

### Implementation choices

- The counted diff lives in `adlc-packs`, because `adlc-signals` cannot depend on it. The level rules in `adlc-signals` stay unchanged.
- Pure-move detection reads the whole text, so a move with an edit inside a test module still counts as a file. Only the line count reads the stripped text.
- Parse each changed Rust file once per count, and reuse the counted diff across `light_fit` and `wide_signals` in one `done`.

### Test plan

- Test: `crates/adlc-packs/tests/it/test_data.rs` adds `counted_diff_leaves_out_test_data_of_the_base`, with rows for the base data globs and for no test data.
- Test: `crates/adlc-packs/tests/it/test_modules.rs` adds `counted_diff_leaves_out_inline_test_module_lines`, with rows for a module-only change, a mixed change and an unparsed file.
- Test: `crates/adlc-next/tests/signals/signals.rs` adds `a_new_file_in_a_new_folder_keeps_the_plan_light`. It is the one new end-to-end test: only a real `done` at plan reads the working tree.
- Test: `crates/adlc-gate/tests/it/gate.rs` adds `the_gate_counts_only_production_code_for_the_light_level`, a table over the diffs of outcomes 1, 2 and 3. It is a crate integration test of the gate, not of the CLI.
- Unchanged: they call `adlc_signals::wide_signals` or read `test_data`, `test_modules` or `at_base`, whose rules stay the same:
  - `crates/adlc-review/tests/it/provenance.rs`
  - `crates/adlc-gate/tests/it/retroactive.rs`
  - `crates/adlc-packs/tests/it/config.rs`
  - `crates/adlc-packs/tests/it/main.rs`
  - `crates/adlc-packs/tests/it/steps.rs`
  - `crates/adlc-packs/tests/it/visual_check_vectors.rs`
  - `crates/adlc-packs/tests/support/mutation_step_packs.rs`
  - `crates/adlc-next/tests/support/builder_session.rs`
  - `crates/adlc-review/tests/it/choice.rs`
- Unchanged: `crates/adlc-gate/tests/it/gate.rs`: its existing rows count no test data or inline test module.
- Unchanged: `crates/adlc-next/tests/signals/signals.rs`: its existing level rows change only production files.
- Unchanged: `crates/adlc-packs/tests/it/test_data.rs`: the config rules of test data stay the same.
- Unchanged: `crates/adlc-packs/tests/it/test_modules.rs`: `find` and `change` stay the same.
- Unchanged: the `wide-change` vectors keep their counts, because the rules in `adlc-signals` stay the same:
  - `conformance/vectors/signals/rules.jsonl`
  - `conformance/vectors/signals/steps.jsonl`
- CI runs `cargo fmt` and `cargo clippy`.

### Checks

Check 1: `cargo nextest run -p adlc-packs -E 'test(counted_diff_leaves_out_test_data_of_the_base)'`
Check 2: `cargo nextest run -p adlc-packs -E 'test(counted_diff_leaves_out_inline_test_module_lines)'`
Check 3: `cargo nextest run -p adlc-next --test signals -E 'test(a_new_file_in_a_new_folder_keeps_the_plan_light)'`
Check 4: `cargo nextest run -p adlc -E 'test(the_cause_of_a_level_change_is_the_first_matching_reason)'`
Check 5: `cargo nextest run -p adlc-gate -E 'test(the_gate_counts_only_production_code_for_the_light_level)'`
