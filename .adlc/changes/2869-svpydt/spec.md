# Show test proof in the run report with a one-line footer hint

## Intent
A reviewer should see how each changed test file proves the change, in one place, without a noisy description footer. The run report gets a Test proof section, and the footer gets one short hint line ([issue #2869](https://github.com/mentimeter/adlc-next/issues/2869)).

## Done when
1. The run report shows a Test proof section after Done when: a counts line and a folded per-file table. Rows: mixed, refused-then-repaired, moved, all failing on the base, preserved-behaviour, and no base proof (no section).
2. With a published run report, the description footer shows one Test proof line, only when a file is not proof or proves only by a build or load failure. The line links to the report's Test proof section. Without a run report, the footer keeps the per-file list.
3. A run that publishes `Visual diff` or `Visual code tour` shows the same counts line and table on that page, with a link to the run report section. A run without a visual page publishes no extra page.

## Behavior choices
- When every test fails on the base, the report shows the counts line and the table, and the footer has no line.
- A preserved-behaviour run shows the route, the kept behaviours and the tests reviewer's result in place of the table.
- A moved file that is not proof counts as not proof in the footer line.
- The visual pages link the run report only when its address is known. Otherwise they name the page in plain text (added by the planning agent).

## Out of scope
- A Test proof section for runs that prove with failing tests written first: the issue leaves it out.
- Weakening any existing check, vector or assertion: the repository rules forbid it, and review checks it.

---

## Appendix

### Links
- `https://github.com/mentimeter/adlc-next/issues/2869`: read, from the run's issue copy, with the owner comment on visual pages.
- `https://github.com/mentimeter/adlc-next/blob/main/docs/contract.md`: read, at the run base in the working tree.

### Changes
- `crates/adlc-core/src/pull_request_step/test_proof.rs` (new): reads the base-proof evidence ([`build_steps.rs`](https://github.com/mentimeter/adlc-next/blob/2194c40244ef8bf08c161ee8b4e25f90650842f3/crates/adlc-core/src/build_steps.rs#L1727) reads it from the passing statement), the `baseTests` stats from [`parts.rs`](https://github.com/mentimeter/adlc-next/blob/2194c40244ef8bf08c161ee8b4e25f90650842f3/crates/adlc-core/src/run_stats/parts.rs#L38-L140), the spec's `- Keeps:` lines and the tests review result. It builds one summary: counts, per-file rows (path, base result, Run B failure, Done-when numbers, moved note), preserved-route facts. It renders the HTML section, the footer line and the fallback list. Paths are scrubbed code spans. Check 1, Check 2, Check 3.
- [`run_report.rs`](https://github.com/mentimeter/adlc-next/blob/2194c40244ef8bf08c161ee8b4e25f90650842f3/crates/adlc-core/src/pull_request_step/run_report.rs#L33-L102): `Report` holds the summary; `render_summary` writes the section with `id="test-proof"` after [`render_evidence`](https://github.com/mentimeter/adlc-next/blob/2194c40244ef8bf08c161ee8b4e25f90650842f3/crates/adlc-core/src/pull_request_step/run_report.rs#L718-L742). Check 1.
- [`statements.rs`](https://github.com/mentimeter/adlc-next/blob/2194c40244ef8bf08c161ee8b4e25f90650842f3/crates/adlc-core/src/statements.rs#L334-L363) `passes_on_base_lines` and [`guide.rs`](https://github.com/mentimeter/adlc-next/blob/2194c40244ef8bf08c161ee8b4e25f90650842f3/crates/adlc-core/src/pull_request_step/guide.rs#L670-L694) `body_with_footer`: with `report` set, one line linking `<report>#test-proof`; without it, today's per-file list. Check 2.
- [`visual_report.rs`](https://github.com/mentimeter/adlc-next/blob/2194c40244ef8bf08c161ee8b4e25f90650842f3/crates/adlc-core/src/pull_request_step/visual_report.rs#L116-L165), [`tour.rs`](https://github.com/mentimeter/adlc-next/blob/2194c40244ef8bf08c161ee8b4e25f90650842f3/crates/adlc-core/src/pull_request_step/tour.rs#L1014-L1056) and [`artifacts.rs`](https://github.com/mentimeter/adlc-next/blob/2194c40244ef8bf08c161ee8b4e25f90650842f3/crates/adlc-core/src/pull_request_step/artifacts.rs#L576-L611): each visual page adds the summary in its own style, with the run report URL from `published_url` when known. Check 3.
- `conformance/vectors/run-state/test-proof.jsonl` (new) and its `Spec` entry in [`lib.rs`](https://github.com/mentimeter/adlc-next/blob/2194c40244ef8bf08c161ee8b4e25f90650842f3/crates/adlc-schema/src/lib.rs#L1149-L1150): one line per row of Done when 1 and 2. Check 1, Check 2.
- [`contract.md`](https://github.com/mentimeter/adlc-next/blob/2194c40244ef8bf08c161ee8b4e25f90650842f3/docs/contract.md?plain=1#L9799-L9860) "`pull-request`: artifacts" gets the summary row and the visual-page rule; [the ADLC block](https://github.com/mentimeter/adlc-next/blob/2194c40244ef8bf08c161ee8b4e25f90650842f3/docs/contract.md?plain=1#L9532-L9640) gets the one-line rule and the fallback; [`base-proof` labels](https://github.com/mentimeter/adlc-next/blob/2194c40244ef8bf08c161ee8b4e25f90650842f3/docs/contract.md?plain=1#L3617-L3621) point to it. No check: docs.

### Implementation choices
- Footer line form: `🧪 Test proof: 1 test file passes on the base and is not proof · 1 proves only by a build or load failure. Details in [the run report](<url>#test-proof).`
- The existing footer fallback row in [`round_trip_tests.rs`](https://github.com/mentimeter/adlc-next/blob/2194c40244ef8bf08c161ee8b4e25f90650842f3/crates/adlc-core/src/round_trip_tests.rs#L176-L226) passes no report, so it stays unchanged.

### Test plan
- Test: `crates/adlc-core/src/pull_request_step/test_proof/tests.rs` runs the vector file for the section and the footer, and a table of visual-page rows.
- Unchanged: the run without a run report keeps today's footer row.
  - `crates/adlc-core/src/round_trip_tests.rs`
- Unchanged: these tests name `statements` or `build_steps` only as modules or helpers; the plan does not change what they call.
  - `crates/adlc-mutator/tests/it/main.rs`
  - `crates/adlc-next/tests/build/build_steps.rs`
  - `crates/adlc-next/tests/build/main.rs`
  - `crates/adlc-next/tests/build/test_command.rs`
  - `crates/adlc-next/tests/build/test_first_packs.rs`
  - `crates/adlc-next/tests/cli/adapter_ops.rs`
  - `crates/adlc-next/tests/lifecycle/no_checkout.rs`
  - `crates/adlc-next/tests/lifecycle/step_table_vectors.rs`

### Checks
Check 1: `cargo nextest run -p adlc-core test_proof::tests::report`
Check 2: `cargo nextest run -p adlc-core test_proof::tests::footer`
Check 3: `cargo nextest run -p adlc-core test_proof::tests::visual`
