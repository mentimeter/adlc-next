# Say level everywhere and reorder the run report sections

## Intent

The run level shows as "Run" in the pull request comment and the run report, but as "Level" in the CI check. This change makes every place say "Level". The run report shows the level once, has a shorter message for missing visual evidence, and puts its sections in the owner's order.

## Done when

1. The ADLC block of the pull request description shows the run level as `🏁 **Level**: <meter>`, such as `🏁 **Level**: deep ●●●●`. No line says `**Run**:`.
2. The run report header and the code tour header show `Level: <meter>`, and the run report shows the level only in its header. The change statistics strip has no level.
3. When the run has no readable visual record, the run report shows only "Visual evidence unavailable.".
4. A run report with its detail shows What is unusual before Follow-ups, then Review, then Visual evidence after Review. The other sections follow in their current order.
5. The Run time section no longer holds the Review section. ADLC builds the Review section apart, so the run report can place it after Follow-ups.

## Behavior choices

- The change statistics strip stays directly above "What is unusual" and moves with it. Its text says it shows scope growth at a glance.
- A run report without its detail still has no "What is unusual" and no "Visual evidence". Only the order of the detail sections changes.
- The CI check already says "Level", so it does not change.
- Other text lines that start with `Run:`, such as the stop and resume messages, name the run id, not the level. They do not change.

## Out of scope

- Any other change to the order of the run report sections.
- The wording of the code tour page apart from its header.

## Changed tests

- `crates/adlc/src/pull_request_step/run_report.rs`: the page test checks the new section order, the level in the header only, and the short visual message.
- `crates/adlc/src/pull_request_step/tour.rs`: the level rows check `Level:` in the headers and the description.
- `crates/adlc/src/pull_request_step/guide.rs`: the level line rows expect `**Level**`.
- `crates/adlc-next/tests/dashboard/run_stats_vectors.rs`: the vector test also checks the Review section on its own.
- `conformance/vectors/run-state/run-stats-block.jsonl`: the Review section leaves the run time vector and gets its own vector.

---

## Appendix

### Links

- [`crates/adlc/src/pull_request_step/guide.rs`](https://github.com/mentimeter/adlc-next/blob/91f4a9df1f0621257bf979cc01bebc2690e3d158/crates/adlc/src/pull_request_step/guide.rs#L566-L569): the level line of the ADLC block. Changes.
- [`crates/adlc/src/pull_request_step/run_report.rs`](https://github.com/mentimeter/adlc-next/blob/91f4a9df1f0621257bf979cc01bebc2690e3d158/crates/adlc/src/pull_request_step/run_report.rs#L688-L695): the header level part. Changes.
- [`crates/adlc/src/pull_request_step/run_report.rs`](https://github.com/mentimeter/adlc-next/blob/91f4a9df1f0621257bf979cc01bebc2690e3d158/crates/adlc/src/pull_request_step/run_report.rs#L759-L900): `render_summary`, which renders Follow-ups and the stats. Changes.
- [`crates/adlc/src/pull_request_step/run_report.rs`](https://github.com/mentimeter/adlc-next/blob/91f4a9df1f0621257bf979cc01bebc2690e3d158/crates/adlc/src/pull_request_step/run_report.rs#L935-L1064): `render_detail`, with the statistics strip and its level, What is unusual and Visual evidence. Changes.
- [`crates/adlc/src/pull_request_step/tour.rs`](https://github.com/mentimeter/adlc-next/blob/91f4a9df1f0621257bf979cc01bebc2690e3d158/crates/adlc/src/pull_request_step/tour.rs#L1227-L1229): the tour header level part. Changes.
- [`crates/adlc/src/run_stats.rs`](https://github.com/mentimeter/adlc-next/blob/91f4a9df1f0621257bf979cc01bebc2690e3d158/crates/adlc/src/run_stats.rs#L995-L1003): `block_linked` appends the Review section. Changes.
- [`crates/adlc/src/run_stats.rs`](https://github.com/mentimeter/adlc-next/blob/91f4a9df1f0621257bf979cc01bebc2690e3d158/crates/adlc/src/run_stats.rs#L1093-L1095): `review_html`. Becomes public as `review`.
- [`crates/adlc-schema/src/lib.rs`](https://github.com/mentimeter/adlc-next/blob/91f4a9df1f0621257bf979cc01bebc2690e3d158/crates/adlc-schema/src/lib.rs#L1470-L1478): the run-stats-block vector schema. Changes.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/91f4a9df1f0621257bf979cc01bebc2690e3d158/docs/contract.md?plain=1#L10010-L10083): the ADLC block level line. Changes.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/91f4a9df1f0621257bf979cc01bebc2690e3d158/docs/contract.md?plain=1#L10314-L10443): the run report summary and detail parts and the header. Changes.

### Changes

- `guide.rs`: the ADLC block item reads `🏁 **Level**`. Check 1.
- `run_report.rs` and `tour.rs`: the header part reads `Level:`. The statistics strip drops its level item. Check 2.
- `run_report.rs`: the missing-visual text drops its second sentence. Check 3.
- `run_report.rs`: the page renders the statistics strip and What is unusual before Follow-ups, then Review, then Visual evidence, when the page has its detail. The rest of the detail keeps its order after the summary. Check 4.
- `run_stats.rs`: `block_linked` no longer appends the Review section. A public `review` builds it, and the report stores it in its own field. The schema gets an optional `review` field for vectors. Check 5.
- `docs/contract.md`: says `Level` in the ADLC block and the header, drops the summary row for the level, and states the new section order. No check: docs.

### Implementation choices

- Render the moved detail sections from small helpers that both the summary order and the detail call, so the detail text stays in one place.

### Test plan

Test: `crates/adlc-next/tests/dashboard/run_stats_vectors.rs`
Test: `conformance/vectors/run-state/run-stats-block.jsonl`
- Unchanged: `crates/adlc/src/pull_request_step/test_proof/tests.rs`: it checks the Test proof section and footer, not the level wording or the section order.

### Checks

Check 1: `cargo nextest run -p adlc the_lines_after_the_duration_line`
Check 2: `cargo nextest run -p adlc the_tour_is_asked_kept_by_change_key_and_asked_again_when_the_code_changes`
Check 3: `cargo nextest run -p adlc the_page_escapes_every_value_and_marks_unplanned_files`
Check 4: `cargo nextest run -p adlc run_report::tests`
Check 5: `cargo nextest run -p adlc-next run_stats_block_vectors_pass`
