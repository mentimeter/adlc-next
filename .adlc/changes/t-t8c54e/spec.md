# Remove the Cost column from the dashboard

## Intent

The owner wants `adlc-next dashboard` to stop showing session cost. The table and the live view drop the Cost column, and the JSON output drops its cost fields (D1).

## Done when

1. The dashboard table shows no Cost column and no dollar or `N/A` cells. Run time is its last column.
2. The live view shows no Cost column. Session is its last column, after Run time.
3. `adlc-next dashboard --json` gives no `session.cost` and no `costPartial` for any run, also when a running OpenCode server reports a cost (D1).
4. A Claude Code run still shows its session name, activity and token total, but no cost (D1).
5. The live view still shows the OpenCode session name that a running server reports.

## Behavior choices

- Request takes the cells that the Cost column used to hold, as with any other dropped column.
- The dashboard still asks a running OpenCode server about each session, for the session name and activity.
- The dashboard skips cost lines in a Claude Code transcript, like other unused lines.
- The JSON `version` stays 1. Only the cost fields go.

## Out of scope

- The cost in `status`, `stats` and the run report. They keep their cost text.

## Changed tests

- `crates/adlc-core/tests/it/dashboard_render.rs`: the cost cell test and the test where Cost gives way to Request go, because the column goes.
- `crates/adlc-core/tests/it/dashboard_render.rs`: the test that Cost is the last column becomes a test that Run time is last. Helpers stop stripping a trailing `N/A` cell. Column positions follow the wider Request.
- `crates/adlc-core/tests/it/dashboard.rs`: the JSON shape and Claude Code tests expect no cost fields. The CLI cost test checks that no output shows cost.
- `crates/adlc-core/tests/it/dashboard.rs`: the server tests check the session reply, not the cost. The session name test drops cost from its checks and its name.
- `crates/adlc-core/tests/it/dashboard_live.rs`: the test data drops the cost field. The Session column test checks that Session comes last.
- `crates/adlc-core/src/dashboard/claude_code.rs`: the transcript test drops its cost expectations.

---

## Appendix

### Links

- [`crates/adlc-core/src/dashboard/render.rs`](https://github.com/mentimeter/adlc-next/blob/b33e0a65b412eb179f02ef8a46e5abab00372ed9/crates/adlc-core/src/dashboard/render.rs#L118-L171) (changes): `Widths` has ten cells; `layout_with` drops Cost before Request falls below seven cells.
- [`crates/adlc-core/src/dashboard/render.rs`](https://github.com/mentimeter/adlc-next/blob/b33e0a65b412eb179f02ef8a46e5abab00372ed9/crates/adlc-core/src/dashboard/render.rs#L516-L522) (changes): `cost_cell`, used only by the Cost column.
- [`crates/adlc-core/src/dashboard/render.rs`](https://github.com/mentimeter/adlc-next/blob/b33e0a65b412eb179f02ef8a46e5abab00372ed9/crates/adlc-core/src/dashboard/render.rs#L613-L616) (changes): `LIVE_ORDER` puts Session before Cost.
- [`crates/adlc-core/src/dashboard/render.rs`](https://github.com/mentimeter/adlc-next/blob/b33e0a65b412eb179f02ef8a46e5abab00372ed9/crates/adlc-core/src/dashboard/render.rs#L830-L1047) (changes): the cost width, the `Cost` header, the cost cell and the ten-entry `codes` and `links` arrays.
- [`crates/adlc-core/src/dashboard/mod.rs`](https://github.com/mentimeter/adlc-next/blob/b33e0a65b412eb179f02ef8a46e5abab00372ed9/crates/adlc-core/src/dashboard/mod.rs#L212-L230) (changes): `Session` serializes `cost` and `costPartial`.
- [`crates/adlc-core/src/dashboard/mod.rs`](https://github.com/mentimeter/adlc-next/blob/b33e0a65b412eb179f02ef8a46e5abab00372ed9/crates/adlc-core/src/dashboard/mod.rs#L686-L707) (changes): sets `cost_partial` and copies the Claude Code cost.
- [`crates/adlc-core/src/dashboard/mod.rs`](https://github.com/mentimeter/adlc-next/blob/b33e0a65b412eb179f02ef8a46e5abab00372ed9/crates/adlc-core/src/dashboard/mod.rs#L878-L884) (changes): `enrich_from_opencode` doc names `session.cost`.
- [`crates/adlc-core/src/dashboard/opencode.rs`](https://github.com/mentimeter/adlc-next/blob/b33e0a65b412eb179f02ef8a46e5abab00372ed9/crates/adlc-core/src/dashboard/opencode.rs#L1-L2) (changes): module doc names cost.
- [`crates/adlc-core/src/dashboard/opencode.rs`](https://github.com/mentimeter/adlc-next/blob/b33e0a65b412eb179f02ef8a46e5abab00372ed9/crates/adlc-core/src/dashboard/opencode.rs#L40-L96) (changes): `Info.cost`, `apply`, `costs` and `load_at`.
- [`crates/adlc-core/src/dashboard/opencode.rs`](https://github.com/mentimeter/adlc-next/blob/b33e0a65b412eb179f02ef8a46e5abab00372ed9/crates/adlc-core/src/dashboard/opencode.rs#L291-L297) (changes): the session reply read sets `cost`.
- [`crates/adlc-core/src/dashboard/claude_code.rs`](https://github.com/mentimeter/adlc-next/blob/b33e0a65b412eb179f02ef8a46e5abab00372ed9/crates/adlc-core/src/dashboard/claude_code.rs#L1-L8) (changes): module doc names cost.
- [`crates/adlc-core/src/dashboard/claude_code.rs`](https://github.com/mentimeter/adlc-next/blob/b33e0a65b412eb179f02ef8a46e5abab00372ed9/crates/adlc-core/src/dashboard/claude_code.rs#L24-L31) (changes): `Summary.cost`.
- [`crates/adlc-core/src/dashboard/claude_code.rs`](https://github.com/mentimeter/adlc-next/blob/b33e0a65b412eb179f02ef8a46e5abab00372ed9/crates/adlc-core/src/dashboard/claude_code.rs#L120-L186) (changes): `summary_in` reads `cost-state` lines.
- [`crates/adlc-core/src/dashboard/live.rs`](https://github.com/mentimeter/adlc-next/blob/b33e0a65b412eb179f02ef8a46e5abab00372ed9/crates/adlc-core/src/dashboard/live.rs#L474-L483) (changes): comment names costs; the merge of known replies stays.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/b33e0a65b412eb179f02ef8a46e5abab00372ed9/docs/contract.md?plain=1#L12239-L12260) (changes): the column list, the live order and the Cost width rule.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/b33e0a65b412eb179f02ef8a46e5abab00372ed9/docs/contract.md?plain=1#L12425-L12567) (changes): the Cost column section, the JSON example, the `cost` field rules, and the Claude Code and OpenCode read rules.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/b33e0a65b412eb179f02ef8a46e5abab00372ed9/docs/contract.md?plain=1#L13309-L13313) (changes): the lower-bound form lists the dashboard as a cost surface.

### Changes

- `render.rs`: remove the Cost column from the layout, the header, the rows and the live order, so each row has nine cells. Remove the rule that drops Cost before Request shrinks, and remove `cost_cell`. Check 1, Check 2.
- `mod.rs`: remove `cost` and `cost_partial` from `Session` and stop copying the Claude Code cost. Update the `enrich_from_opencode` doc. Check 3, Check 4.
- `opencode.rs`: remove `Info.cost`, its read from the session reply, its copy in `apply`, `costs` and `load_at`. Update the module doc. Check 3, Check 5.
- `claude_code.rs`: remove `Summary.cost` and the `cost-state` read. Update the docs. Check 4.
- `live.rs`: the comment names session names only. No check: comment.
- `docs/contract.md`: remove every dashboard cost rule and the dashboard from the lower-bound surfaces. No check: docs.

### Implementation choices

- `crate::lower_bound::usd` stays; `stop_point.rs` uses it.
- Server tests that called `load_at` call `load_info_at` and check `gone` in place of the cost.

### Test plan

- Test: `crates/adlc-core/tests/it/dashboard_render.rs`: `run_time_is_the_last_column` replaces `cost_is_the_last_right_aligned_column`. At 160 columns the header ends with `Run time`, every row ends at its Run time cell, and no row holds `$` or `N/A`.
- Test: `crates/adlc-core/tests/it/dashboard_live.rs`: `session_column_shows_the_session_name_and_search_matches_it` checks that Session follows Run time and that the header has no `Cost`.
- Test: `crates/adlc-core/tests/it/dashboard.rs`: `cli_shows_no_cost` replaces `cli_shows_cost_from_a_running_server_and_na_without_one`. The server reports cost 1200.43; the table has no `Cost` and no `$1,200.43`; the JSON session has no `cost` and no `costPartial` key.
- Test: `crates/adlc-core/tests/it/dashboard.rs`: `claude_code_runs_open_with_resume_and_read_their_own_files` keeps its `cost-state` line and expects sessions without `cost`, with title, tokens and activity as before.
- Test: `crates/adlc-core/tests/it/dashboard.rs`: `session_title_comes_with_the_session_reply` replaces `session_title_comes_with_the_cost_in_one_request`. Names, `gone` and the reply rules stay as they are.
- Unchanged: these tests call other `render` functions that this change does not touch.
  - `crates/adlc-gate/tests/it/gate_practices.rs`
  - `crates/adlc-packs/tests/it/reconcile_vectors.rs`
- Unchanged: these tests use the harness `claude_code` module, not the dashboard's Claude Code reader.
  - `crates/adlc-conformance/tests/it/core.rs`
  - `crates/adlc-core/src/claude_code/tests.rs`
  - `crates/adlc-core/tests/it/build_steps.rs`
  - `crates/adlc-core/tests/it/claude_code_setup.rs`
- Unchanged: these tests match only by a similar test name; they cover run usage, which this change does not touch.
  - `crates/adlc-core/tests/it/run_usage.rs`
  - `crates/adlc-core/tests/it/run_usage_extra.rs`

### Checks

Check 1: `cargo nextest run -p adlc-core run_time_is_the_last_column`
Check 2: `cargo nextest run -p adlc-core session_column_shows_the_session_name_and_search_matches_it`
Check 3: `cargo nextest run -p adlc-core cli_shows_no_cost`
Check 4: `cargo nextest run -p adlc-core claude_code_runs_open_with_resume_and_read_their_own_files`
Check 5: `cargo nextest run -p adlc-core session_title_comes_with_the_session_reply`
