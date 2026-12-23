# Remove the Cost column from the dashboard

## Intent

The owner wants `adlc-next dashboard` to stop showing the Cost column. The table and the live view drop it, and the other columns get its space.

## Done when

1. The dashboard table shows no Cost column and no dollar or `N/A` cells. Run time is its last column.
2. The live view shows no Cost column. Session is its last column, after Run time.
3. `adlc-next dashboard --json` still gives `session.cost` and `costPartial` for each run (D1).

## Behavior choices

- Request takes the cells that the Cost column used to hold, as with any other dropped column.
- The dashboard still asks a running OpenCode server for session names and activity, because the Session and In step columns need them.

## Out of scope

- The cost in `status`, `stats` and the run report. They keep their cost text.
- The cost data that the dashboard reads from OpenCode and Claude Code sessions. The JSON output keeps it (D1).

## Changed tests

- `crates/adlc-core/tests/it/dashboard_render.rs`: the cost cell format test and the test where Cost gives way to Request go, because the column goes.
- `crates/adlc-core/tests/it/dashboard_render.rs`: the test that Cost is the last right-aligned column becomes a test that Run time is the last column.
- `crates/adlc-core/tests/it/dashboard_render.rs`: helpers and tests that strip a trailing `N/A` cell no longer strip it. Tests that pin column positions at wide terminals follow the wider Request.
- `crates/adlc-core/tests/it/dashboard.rs`: the CLI cost test no longer expects a Cost header or a `$1,200.43` cell in the table; it keeps the JSON cost assertion.
- `crates/adlc-core/tests/it/dashboard_live.rs`: the Session column test checks that Session comes last, in place of before Cost.

---

## Appendix

### Links

- [`crates/adlc-core/src/dashboard/render.rs`](https://github.com/mentimeter/adlc-next/blob/b33e0a65b412eb179f02ef8a46e5abab00372ed9/crates/adlc-core/src/dashboard/render.rs#L118-L171) (changes): `Widths` has ten cells; `layout_with` drops Cost before Request falls below seven cells.
- [`crates/adlc-core/src/dashboard/render.rs`](https://github.com/mentimeter/adlc-next/blob/b33e0a65b412eb179f02ef8a46e5abab00372ed9/crates/adlc-core/src/dashboard/render.rs#L516-L522) (changes): `cost_cell`, used only by the Cost column.
- [`crates/adlc-core/src/dashboard/render.rs`](https://github.com/mentimeter/adlc-next/blob/b33e0a65b412eb179f02ef8a46e5abab00372ed9/crates/adlc-core/src/dashboard/render.rs#L613-L616) (changes): `LIVE_ORDER` puts Session before Cost.
- [`crates/adlc-core/src/dashboard/render.rs`](https://github.com/mentimeter/adlc-next/blob/b33e0a65b412eb179f02ef8a46e5abab00372ed9/crates/adlc-core/src/dashboard/render.rs#L830-L1047) (changes): the cost width, the `Cost` header, the cost cell and the ten-entry `codes` and `links` arrays.
- [`crates/adlc-core/src/dashboard/mod.rs`](https://github.com/mentimeter/adlc-next/blob/b33e0a65b412eb179f02ef8a46e5abab00372ed9/crates/adlc-core/src/dashboard/mod.rs#L215-L221) (stays): the JSON `cost` and `costPartial` fields.
- [`crates/adlc-core/src/dashboard/opencode.rs`](https://github.com/mentimeter/adlc-next/blob/b33e0a65b412eb179f02ef8a46e5abab00372ed9/crates/adlc-core/src/dashboard/opencode.rs#L40-L71) (stays): the server read that fills cost, names and activity.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/b33e0a65b412eb179f02ef8a46e5abab00372ed9/docs/contract.md?plain=1#L12239-L12260) (changes): the column list, the live order and the Cost width rule. Also lines 12425–12438 (the Cost column section) and 13311 (the list of cost surfaces).

### Changes

- `render.rs`: remove the Cost column from the layout, the header, the rows and the live order, so each row has nine cells. Remove the rule that drops Cost before Request shrinks, and remove `cost_cell`. Check 1, Check 2, Check 3.
- `docs/contract.md`: drop Cost from the column list and the live order, remove the Cost width rule and the Cost column section, and drop the dashboard from the cost surfaces. Keep the JSON `cost` and `costPartial` rules. No check: docs.

### Implementation choices

- `crate::lower_bound::usd` stays; `stop_point.rs` uses it.

### Test plan

- Test: `crates/adlc-core/tests/it/dashboard_render.rs`: `run_time_is_the_last_column` replaces `cost_is_the_last_right_aligned_column`. With known costs at 160 columns, the header ends with `Run time`, every row ends at the Run time cell, and no row holds `$` or `N/A`.
- Test: `crates/adlc-core/tests/it/dashboard_live.rs`: `session_column_shows_the_session_name_and_search_matches_it` checks that Session follows Run time and that the header has no `Cost`.
- Test: `crates/adlc-core/tests/it/dashboard.rs`: `cli_shows_cost_only_in_json` replaces `cli_shows_cost_from_a_running_server_and_na_without_one`. The table has no `Cost` and no `$1,200.43`; the JSON keeps `session.cost` at 1200.43.
- Unchanged: these tests call other `render` functions that this change does not touch.
  - `crates/adlc-gate/tests/it/gate_practices.rs`
  - `crates/adlc-packs/tests/it/reconcile_vectors.rs`

### Checks

Check 1: `cargo nextest run -p adlc-core run_time_is_the_last_column`
Check 2: `cargo nextest run -p adlc-core session_column_shows_the_session_name_and_search_matches_it`
Check 3: `cargo nextest run -p adlc-core cli_shows_cost_only_in_json`
