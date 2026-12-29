# Say level everywhere and reorder the run report sections

## Intent

The pull request comment and run report say "Run" for the level; the CI check says "Level". All will say "Level". The run report also gets the owner's section order and more compact sections.

## Done when

1. The ADLC block of the pull request description shows `🏁 **Level**: <meter>`, such as `🏁 **Level**: deep ●●●●`. No line says `**Run**:`.
2. The run report and code tour headers show `Level: <meter>`. The run report shows the level only in its header.
3. Without a readable visual record, the run report shows only "Visual evidence unavailable.". The Validation overview shows one line, such as `✓ 6 passed · 0 failed · 1 other`, then a tag per step with its name and result, colored by that result, then the footnote.
4. A run report with its detail shows What is unusual, Follow-ups, Review, then Visual evidence. Other sections keep their order.
5. ADLC builds Review apart from Run time. Review shows a funnel from raised to fixed, dismissed, not fixed and follow-up counts. Then a "Reviewed by" tag per reviewer, amber when it left a follow-up, and a folded table of counts by step and reviewer. A clean review shows "nothing to fix". Review has no "Changed files" line.
6. The run report's Done when table is folded by default.

## Behavior choices

- The change statistics strip stays directly above What is unusual and moves with it.
- A run report without its detail still has no What is unusual and no Visual evidence.
- A stats section with no reviewers shows no Review section.
- A run report without its detail has no statistics strip, so it shows the `Changed files: N, outside the planned scope: N.` line after Review.
- The CI check and lines such as `Run: <id>` that name the run id do not change.

## Out of scope

- Any other change to the run report section order.
- The code tour wording apart from its header.

## Changed tests

- `crates/adlc/src/pull_request_step/run_report.rs`: the page tests expect each new outcome above.
- `crates/adlc/src/pull_request_step/tour.rs`: the level rows expect `Level:`.
- `crates/adlc/src/pull_request_step/guide.rs`: the level line rows expect `**Level**`.
- `crates/adlc-next/tests/dashboard/run_stats_vectors.rs`: the vector test also checks the Review section alone.
- `conformance/vectors/run-state/run-stats-block.jsonl`: Review leaves the run time vector. Its own vectors cover findings, a clean review, a not-fixed finding and no reviewers, each with the folded table.

---

## Appendix

### Links

- [`crates/adlc/src/pull_request_step/guide.rs`](https://github.com/mentimeter/adlc-next/blob/91f4a9df1f0621257bf979cc01bebc2690e3d158/crates/adlc/src/pull_request_step/guide.rs#L566-L569): the level line of the ADLC block. Changes.
- [`crates/adlc/src/pull_request_step/run_report.rs`](https://github.com/mentimeter/adlc-next/blob/91f4a9df1f0621257bf979cc01bebc2690e3d158/crates/adlc/src/pull_request_step/run_report.rs#L688-L695): the header level part. Changes.
- [`crates/adlc/src/pull_request_step/run_report.rs`](https://github.com/mentimeter/adlc-next/blob/91f4a9df1f0621257bf979cc01bebc2690e3d158/crates/adlc/src/pull_request_step/run_report.rs#L759-L900): `render_summary`, which renders Follow-ups and the stats. Changes.
- [`crates/adlc/src/pull_request_step/run_report.rs`](https://github.com/mentimeter/adlc-next/blob/91f4a9df1f0621257bf979cc01bebc2690e3d158/crates/adlc/src/pull_request_step/run_report.rs#L935-L1064): `render_detail`, with the statistics strip and its level, What is unusual and Visual evidence. Changes.
- [`crates/adlc/src/pull_request_step/run_report.rs`](https://github.com/mentimeter/adlc-next/blob/91f4a9df1f0621257bf979cc01bebc2690e3d158/crates/adlc/src/pull_request_step/run_report.rs#L731-L760): `render_evidence`, the Done when table. Changes.
- [`crates/adlc/src/pull_request_step/run_report.rs`](https://github.com/mentimeter/adlc-next/blob/91f4a9df1f0621257bf979cc01bebc2690e3d158/crates/adlc/src/pull_request_step/run_report.rs#L1076-L1100): the Validation overview. Changes.
- [`crates/adlc/src/pull_request_step/tour.rs`](https://github.com/mentimeter/adlc-next/blob/91f4a9df1f0621257bf979cc01bebc2690e3d158/crates/adlc/src/pull_request_step/tour.rs#L1227-L1229): the tour header level part. Changes.
- [`crates/adlc/src/run_stats.rs`](https://github.com/mentimeter/adlc-next/blob/91f4a9df1f0621257bf979cc01bebc2690e3d158/crates/adlc/src/run_stats.rs#L995-L1003): `block_linked` appends the Review section. Changes.
- [`crates/adlc/src/run_stats.rs`](https://github.com/mentimeter/adlc-next/blob/91f4a9df1f0621257bf979cc01bebc2690e3d158/crates/adlc/src/run_stats.rs#L1093-L1095): `review_html`. Becomes public as `review`.
- [`crates/adlc/src/run_stats.rs`](https://github.com/mentimeter/adlc-next/blob/91f4a9df1f0621257bf979cc01bebc2690e3d158/crates/adlc/src/run_stats.rs#L1095-L1145): the Review totals line, table and scope line. Changes.
- [`conformance/vectors/run-state/run-stats-block.jsonl`](https://github.com/mentimeter/adlc-next/blob/91f4a9df1f0621257bf979cc01bebc2690e3d158/conformance/vectors/run-state/run-stats-block.jsonl#L1-L14): the run time vectors. Changes.
- [`crates/adlc-schema/src/lib.rs`](https://github.com/mentimeter/adlc-next/blob/91f4a9df1f0621257bf979cc01bebc2690e3d158/crates/adlc-schema/src/lib.rs#L1470-L1478): the run-stats-block vector schema. Changes.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/91f4a9df1f0621257bf979cc01bebc2690e3d158/docs/contract.md?plain=1#L10010-L10083): the ADLC block level line. Changes.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/91f4a9df1f0621257bf979cc01bebc2690e3d158/docs/contract.md?plain=1#L10314-L10443): the run report parts, header, Review, Done-when table and Validation overview. Changes.

### Changes

- `guide.rs`: the ADLC block item reads `🏁 **Level**`. Check 1.
- `run_report.rs` and `tour.rs`: the header part reads `Level:`. The statistics strip drops its level item. Check 2.
- `run_report.rs`: the missing-visual text drops its second sentence. The Validation overview renders a count line and one tag per step with its result. Check 3.
- `run_report.rs`: the Done when table sits in a closed `<details>`. Check 6.
- `run_report.rs`: the page renders the statistics strip and What is unusual before Follow-ups, then Review, then Visual evidence, when the page has its detail. The rest of the detail keeps its order after the summary. Without detail, the scope line follows Review. Check 4.
- `run_stats.rs`: `block_linked` no longer appends the Review section. A public `review` builds it, and the report stores it in its own field. The schema gets an optional `review` field for vectors. The Review section renders the funnel, reviewer tags and folded table, without the scope line. A public `scope_line` builds the line for reports without detail. Check 5.
- `docs/contract.md`: says `Level` in the ADLC block and the header, drops the summary row for the level, and states the new section order. It describes the new Review, the scope line without detail, the Validation overview and folded Done when table. No check: docs.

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
Check 6: `cargo nextest run -p adlc an_answer_names_who_gave_it_and_how`
