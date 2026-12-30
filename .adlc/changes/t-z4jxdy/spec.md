# Move branch test notices from the pull request body to the run report

## Intent

Pull request bodies should hold only content for human reviewers. A retroactive run now adds a line for each changed older test to the body, with a restore id.

It also adds a long line for each removed test. The owner finds them noise. Both kinds of line move to the run report page on the pull request.

## Done when

1. In a retroactive run that changes a test from before the run's starting commit, the pull request body names neither that test nor its restore id. The run report page lists the test with its restore id.
2. A test removal that the tests reviewer confirmed no longer shows in the pull request body. The run report page lists it with its full record.
3. The ADLC status comment on the pull request still names each changed test and the id to restore it.

## Behavior choices

- The run report section shows whenever ADLC publishes the run report, with or without its detail sections. It does not make the report count the run as unusual.

## Out of scope

- The ADLC status comment on the pull request. It keeps its lines for changed and removed tests.
- Other warnings in the ADLC block of the body, such as heavy load or flagged failures.
- How ADLC decides that a test changed. Adding assertions inside an existing test still counts as a change.
- Runs that publish no artifacts. Their pull request shows these tests only in the ADLC status comment.

## Changed tests

- `crates/adlc-next/tests/retroactive/retroactive_steps.rs`: the test that guts a branch test now checks that the body leaves out the test and its restore id, and that the run report page lists both. Its name changes to say so.
- `crates/adlc/src/pull_request_step/guide.rs`: the unit test of the removal line leaves with the code it tests.
- `crates/adlc/src/pull_request_step/run_report.rs`: it gets that unit test as `the_run_report_lists_a_confirmed_removal_with_every_record_field`, which also checks that the rendered page holds the removal line.

## Outside states

- GitHub pull request body — retroactive run with a changed branch test: the body has no line for it. Test: `crates/adlc-next/tests/retroactive/retroactive_steps.rs`
- GitHub pull request artifact — retroactive run with a changed branch test: the run report page lists the test and its restore id. Test: `crates/adlc-next/tests/retroactive/retroactive_steps.rs`
- GitHub status comment — retroactive run with a changed branch test: the comment names the test and its restore id. Test: `crates/adlc-gate/tests/it/retroactive.rs`

---

## Appendix

### Links

- `https://github.com/mentimeter/mm-js/pull/43023`: read. The body has since been edited; the changed-test line is no longer in it. The context note quotes the line.

### Changes

- [`crates/adlc/src/pull_request_step/guide.rs`](https://github.com/mentimeter/adlc-next/blob/0be031cc36df0a901e8d1f4febcb81c80cf6fd91/crates/adlc/src/pull_request_step/guide.rs#L738-L772): `body_with_footer` stops reading branch test removals and changes, and pushes neither the "🗑️ Removed branch test" nor the "⚠️ The run changed branch test" line into `incomplete`. Check 1, Check 2.
- [`crates/adlc/src/pull_request_step/guide.rs`](https://github.com/mentimeter/adlc-next/blob/0be031cc36df0a901e8d1f4febcb81c80cf6fd91/crates/adlc/src/pull_request_step/guide.rs#L617-L686): `removal_description_line` and `confirmed_removals` move to `run_report.rs`, without the leading `- ` bullet. Check 2.
- [`crates/adlc/src/pull_request_step/run_report.rs`](https://github.com/mentimeter/adlc-next/blob/0be031cc36df0a901e8d1f4febcb81c80cf6fd91/crates/adlc/src/pull_request_step/run_report.rs#L100-L113): `Report` gets a `branch_tests: Vec<String>` field. Check 1, Check 2.
- [`crates/adlc/src/pull_request_step/run_report.rs`](https://github.com/mentimeter/adlc-next/blob/0be031cc36df0a901e8d1f4febcb81c80cf6fd91/crates/adlc/src/pull_request_step/run_report.rs#L427-L462): `Report::read` fills `branch_tests` with the logic that leaves `body_with_footer`, using `commit` as the head. A confirmed removal gives its record line; each other changed path gives "The run changed branch test `<path>` after the recorded head `<sha>`: restore blob `<blob>`." Check 1, Check 2.
- [`crates/adlc/src/pull_request_step/run_report.rs`](https://github.com/mentimeter/adlc-next/blob/0be031cc36df0a901e8d1f4febcb81c80cf6fd91/crates/adlc/src/pull_request_step/run_report.rs#L934-L945): after "Tests outside the change", `render_summary` writes a section "Branch tests changed after the recorded head (N)" with one `<li>` per line, through `report_markdown::inline` and the escape. It shows with or without `detail`. `exceptions()` does not change. Check 1, Check 2.
- [`crates/adlc/src/signals.rs`](https://github.com/mentimeter/adlc-next/blob/0be031cc36df0a901e8d1f4febcb81c80cf6fd91/crates/adlc/src/signals.rs#L484-L512): `retroactive_test_changes` stays; its caller moves to `run_report.rs`. Check 1.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/0be031cc36df0a901e8d1f4febcb81c80cf6fd91/docs/contract.md?plain=1#L3504-L3508): "The pull request description lists each changed path with its blob id at `H`" becomes the run report and the gate status comment. Check 1.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/0be031cc36df0a901e8d1f4febcb81c80cf6fd91/docs/contract.md?plain=1#L3541-L3543): "The pull request description lists each confirmed removal with its record" becomes the run report. Check 2.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/0be031cc36df0a901e8d1f4febcb81c80cf6fd91/docs/contract.md?plain=1#L3684-L3686): "keeps the notice of the pull request description and the gate status comment" becomes "of the run report and the gate status comment". Check 1, Check 3.
- [`crates/adlc-next/tests/retroactive/retroactive_steps.rs`](https://github.com/mentimeter/adlc-next/blob/0be031cc36df0a901e8d1f4febcb81c80cf6fd91/crates/adlc-next/tests/retroactive/retroactive_steps.rs#L1219-L1284): rename `a_branch_test_gutted_after_the_recorded_head_raises_the_signal_and_lists_its_blob` to `a_branch_test_gutted_after_the_recorded_head_lists_its_blob_in_the_run_report`, with its `fixture::isolated` key. Assert the body holds neither `blob` nor "changed branch test". Assert `artifacts/adlc-run-report.html` in the run folder holds `tests/expected.rs` and `blob`; when the fixture writes no page, run the `artifacts` verb for the run first. Keep the signal and `tests` reviewer assertions. Check 1.

Unchanged, relied on:

- [`crates/adlc-gate/src/lib.rs`](https://github.com/mentimeter/adlc-next/blob/0be031cc36df0a901e8d1f4febcb81c80cf6fd91/crates/adlc-gate/src/lib.rs#L538-L551) writes the changed and removed test lines in the gate status comment. Check 3.
- [`crates/adlc/src/pull_request_step/artifacts.rs`](https://github.com/mentimeter/adlc-next/blob/0be031cc36df0a901e8d1f4febcb81c80cf6fd91/crates/adlc/src/pull_request_step/artifacts.rs#L879-L900) `publish_run_report` reads and publishes the report.

### Implementation choices

- The section is not an exception: the owner called it low priority, so it does not turn on the report's detail sections.
- Remove the body lines outright, with no setting.

### Test plan

- Unchanged: the status comment keeps its lines; its test runs as it is.
  - `crates/adlc-gate/tests/it/retroactive.rs`
- Unchanged: `crates/adlc/src/pull_request_step/test_proof/tests.rs`: it calls `body_with_footer` for the Test proof line, which the plan does not touch.

CI runs `cargo fmt --check` and `cargo clippy -- -D warnings`.

### Checks

Check 1: `cargo nextest run -p adlc-next a_branch_test_gutted_after_the_recorded_head`
Check 2: `cargo nextest run -p adlc the_run_report_lists_a_confirmed_removal_with_every_record_field`
Check 3: `cargo nextest run -p adlc-gate test_edited_after_base_proof_shows_in_the_comment`
