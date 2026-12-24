# Tidy the live dashboard and stop the In step clock of quiet runs

## Intent

The live dashboard has layout faults and a wrong In step time for quiet runs. This change fixes both and adds a Status line. It also drops the Tokens row, narrows `a`, aligns details, names the harness on the Session id row and keeps the Chat age width steady.

## Done when

1. The second key line puts each key under the key above it.
2. A blank line follows an expanded run before the next run of its group.
3. The count line no longer says how many older runs are hidden.
4. An expanded run shows a Status line below its request line: state emoji and word, phase, run time, time in step.
5. In step stops at the last activity of an idle, stalled, failed, stopped or abandoned run, and at the start of a wait.
6. The In step colour follows this time. (added by the planning agent)
7. An expanded run has no Tokens row.
8. `a` expands Working and idle runs, and Stalled and failed or Stopped runs only when the cursor is in that section.
9. Details of an expanded run start in the Session column and line up. The label `Request` reads `Session`.
10. The line of an expanded run shows no session value.
11. The Session id row shows the coloured harness name after the id, such as `8dcd… (Claude)`.
12. In Chat, the age after each message, such as `12m ago`, keeps one width across seconds, minutes and one or two digits. Long ages such as `1h 20m` may stay wider.

## Behavior choices

- A done run shows no In step in Status.
- Idle stops counting too.
- Stop at the wait, skip waits: a waiting run shows the time before it asked.
- Only the older-hidden hint goes. `A hides older runs` stays.
- Your list, by section: Right, `e` and Enter still open the runs that `a` leaves closed. `a` collapses all visible runs when all it would expand are open.
- Rename and call the id row Session id.
- Blank the row's Session cell.

## Out of scope

- The Run time column and the JSON.
- Item 6, the checkpoint question. The owner chose to ignore it for now.
- A new key.
- The width of the speaker name in Chat.

## Changed tests

- `crates/adlc-next/tests/it/dashboard_render.rs`: the fixture sets each row's last activity to now, so each state still shows `1m`.
- `crates/adlc-next/tests/it/dashboard_live.rs`: footer padding, the blank line, the details indent and labels, rows found by number, and `a`.

---

## Appendix

### Links

- [`crates/adlc-core/src/dashboard/render.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-core/src/dashboard/render.rs#L652-L666): changed. `clock_cell` counts from the step start to now for every open state.
- [`crates/adlc-core/src/dashboard/render.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-core/src/dashboard/render.rs#L1086-L1233): changed. The row loop takes the In step time and colour, empties the Session cell of an expanded run, passes the Session column start to `expanded_lines`, and adds the blank line after an expanded run.
- [`crates/adlc-core/src/dashboard/render.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-core/src/dashboard/render.rs#L266-L306): changed. The fixed indent and label width of `label_cell` follow the Session column and the label `Session id`.
- [`crates/adlc-core/src/dashboard/render.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-core/src/dashboard/render.rs#L421-L562): changed. `expanded_lines` gains the Status section and loses the Tokens row.
- [`crates/adlc-core/src/dashboard/render.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-core/src/dashboard/render.rs#L564-L575): removed. `tokens_text` has no other caller.
- [`crates/adlc-core/src/dashboard/mod.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-core/src/dashboard/mod.rs#L540-L555): kept. `step_elapsed` already gives the active time of the open step.
- [`crates/adlc-core/src/dashboard/view.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-core/src/dashboard/view.rs#L1637-L1642): changed. The two key lines come from one call.
- [`crates/adlc-core/src/dashboard/view.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-core/src/dashboard/view.rs#L1752-L1832): changed. `key_row` pads each key to a shared column width.
- [`crates/adlc-core/src/dashboard/view.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-core/src/dashboard/view.rs#L845-L860): changed. The `a` key picks the runs it expands.
- [`crates/adlc-core/src/dashboard/view.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-core/src/dashboard/view.rs#L1846-L1869): changed. The `a expand` and `a collapse` label uses the same runs.
- [`crates/adlc-core/src/dashboard/view.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-core/src/dashboard/view.rs#L1916-L1937): changed. `count_text` drops the older-hidden hint.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/docs/contract.md?plain=1#L12574-L12590): changed. The count line and the key lines.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/docs/contract.md?plain=1#L12597-L12626): changed. The Expanded rows table, the details column, its labels, its rules and the blank line.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/docs/contract.md?plain=1#L12671): changed. The `a` row of the Keys table.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/docs/contract.md?plain=1#L12923-L12930): changed. The In step column rules.
- [`crates/adlc-next/tests/it/dashboard_live.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-next/tests/it/dashboard_live.rs#L632-L676): changed. The footer test.
- [`crates/adlc-next/tests/it/dashboard_live.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-next/tests/it/dashboard_live.rs#L294-L372): changed. The test that presses `a` on the sample rows.
- [`crates/adlc-next/tests/it/dashboard_live.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-next/tests/it/dashboard_live.rs#L1563-L1610): changed. The expand keys test.
- [`crates/adlc-next/tests/it/dashboard_live.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-next/tests/it/dashboard_live.rs#L1516-L1560): changed. The selection test finds an expanded row by its request text.
- [`crates/adlc-next/tests/it/dashboard_live.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-next/tests/it/dashboard_live.rs#L2022-L2058): changed. The Chat test expects the old indent.
- [`crates/adlc-next/tests/it/dashboard_live.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-next/tests/it/dashboard_live.rs#L1674-L1856): changed. The expanded sections test gains the Status line.
- [`crates/adlc-next/tests/it/dashboard_render.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-next/tests/it/dashboard_render.rs#L27-L125): changed. The shared fixture.
- [`crates/adlc-core/src/dashboard/render.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-core/src/dashboard/render.rs#L363-L387): changed. `chat_lines` sets the width of the age column.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/docs/contract.md?plain=1#L12637-L12638): changed. The age rule of the Chat section.

### Changes

- `crates/adlc-core/src/dashboard/render.rs`: `clock_cell` uses `step_elapsed` for every state except Done, so the cell and its colour age stop at the last activity, or at the start of a wait. Check 5, Check 6.
- `crates/adlc-core/src/dashboard/render.rs`: `expanded_lines` adds a Status section after Request. The row loop pushes a blank line after an expanded run that is not last in its group, and counts it in the row's lines, so scrolling still fits. The Tokens row and `tokens_text` go. Check 2, Check 4, Check 7.
- `crates/adlc-core/src/dashboard/render.rs`: `label_cell` and the sections take their indent from the start of the Session column in place of 6 cells. The label `Request` becomes `Session`, and the id row becomes `Session id`. The row loop leaves the Session cell of an expanded run empty. Check 9, Check 10.
- `crates/adlc-core/src/dashboard/render.rs`: the `Session id` row adds ` (` and the harness name after the id, from the row's harness. The name uses the existing colour helper, so `NO_COLOR` and plain terminals show no colour. Check 11.
- `crates/adlc-core/src/dashboard/view.rs`: the two key lines are built together. Each column takes the wider width of its two keys, and the names drop for both lines at once. `count_text` drops the older-hidden hint. Check 1, Check 3.
- `crates/adlc-core/src/dashboard/view.rs`: the `a` key expands the Working and idle runs, and the runs of the cursor's section when it is Stalled and failed or Stopped. The key label uses the same runs. Check 8.
- `crates/adlc-core/src/dashboard/render.rs`: `chat_lines` pads each age to at least the width of `59m ago`, in place of the widest age shown. A longer age widens the column for that frame only. Check 12.
- `docs/contract.md`: the count line, key lines, Expanded rows, the harness name, the `a` key, the Chat age width and In step rules match the code. No check: docs.

### Implementation choices

- Status text: `<state emoji> Status: <state> in <phase> (<run time>), in step for <in step>`, such as `🧊 Status: stalled in P4 Build (2h 5m), in step for 41m`. Phase is the step label without the percentage. ASCII mode uses the ASCII state symbol.
- A done run reads `✅ Status: done (1h 30m)`. The text after `in step for` is left out when In step shows `--` or `session gone`.
- A run with no phase, or a request not yet saved, shows no Status line.
- The Status line is the last section to give way when the screen is short.
- Both key lines drop the key names together on a narrow screen.
- `a` acts on the Working and idle section, plus the cursor's own section when it is Stalled and failed or Stopped. A Starting run counts as Working. With no such run, `a` shows a message that names `e` and Right.
- The Session id, Branch and Folder rows keep their order. The pin stays on the first one shown. The `tokens` value stays in the dashboard JSON.
- The details start at the first cell of the Session column. When the table hides that column, or fewer than 24 cells would remain for the content, they keep the indent of 6 cells.
- The harness name follows the full id: `Claude` for `claude-code`, `OpenCode` for `opencode`. The id wraps as before, and the name goes after its last piece, on its own line when it does not fit.
- Only the name is coloured: magenta for `Claude`, cyan for `OpenCode`, in basic 16-colour codes. The id stays plain. A run with no known harness shows the id alone. Yellow and red stay free, as they mean quiet in In step. The label stays `Session id`, as the owner chose.
- The `stopped` text that stands in for the phase stays in the row line. The Session line below shows the request, and Title shows the full name.
- The minimum age width is 7 cells, the width of `59m ago`. It applies only when a message shows an age. Messages with no time add no gap. The speaker name and the `v` page header keep their widths.

### Test plan

Test: `crates/adlc-next/tests/it/dashboard_live.rs`
- New `chat_ages_keep_a_steady_width`: a table over ages of 5s, 59s, 1m, 9m, 12m and 59m, one or two messages, with and without emoji. The text starts in the same column in every case. A `1h 20m` age and a message with no time are rows too. The existing Chat test keeps its expected text, as its ages are already 7 cells wide.
- New `key_lines_put_each_key_in_the_column_of_the_key_above`: a table over plain, emoji with cursor moves, and a narrow width, with and without selected runs. Each key of the ADLC line starts in the column of the View key above it.
- New `an_expanded_run_is_followed_by_a_blank_line_inside_its_group`: a table over an expanded run that is first, middle or last in its group, and a collapsed run. Only a run with a successor gets the blank line.
- New `the_count_line_shows_counts_and_no_older_hidden_hint`: a snapshot with 96 hidden runs, with a filter and with selected runs. The count, `selected` and `Esc clears` stay, and `A hides older runs` stays while all runs show.
- New `an_expanded_run_shows_its_status_below_the_request`: a table over working, idle, stalled, failed, stopped, waiting and done rows, with and without emoji.
- New `a_expands_active_runs_and_only_the_cursor_section_of_failed_and_stopped`: a table over rows in every state, with the cursor in each section. It lists the open rows, then a second press that closes every row, the `a` label, and a case with no run to expand.
- New `an_expanded_run_leaves_out_the_tokens_row_and_keeps_its_places`: a table over a run with and without a token total, with and without emoji. Session id, Branch and Folder stay, and neither the label nor the total shows.
- New `an_expanded_run_starts_its_details_in_the_session_column`: a table over a wide, a medium and a narrow screen, with and without emoji and cursor moves. Each detail starts in the column of the Session header and no line reads `Request`. A table without that column keeps the old indent.
- New `an_expanded_run_leaves_its_session_cell_empty`: a table over expanded and collapsed runs, with and without a session name, and a stopped run. Only the expanded run has an empty cell, and its number, repository and phase stay.
- New `the_session_id_row_names_the_harness_and_colours_only_its_name`: a table over Claude, OpenCode and no harness, with colour, `NO_COLOR` and no cursor moves. The id is never coloured, and no harness shows no brackets.

Test: `crates/adlc-next/tests/it/dashboard_render.rs`
- New `in_step_stops_at_the_last_activity_of_a_quiet_run`: a table of state, last activity, wait start and earlier waits against the expected cell. It covers each state of Done when 5.
- New `in_step_colour_follows_the_active_time_of_a_quiet_run`: a stalled row with an old step start and a recent last activity has no colour. One with 45 minutes of active time is yellow.
- Unchanged: Done rows, `session gone` and the column widths keep their behavior.
  - `crates/adlc-next/tests/it/dashboard_render.rs`

Test: `crates/adlc-core/src/dashboard/tests.rs`
- Unchanged: the clock function that the plan reads is not changed, and its own cases still hold.
  - `crates/adlc-core/src/dashboard/tests.rs`

Test: `crates/adlc-next/tests/it/dashboard.rs`
- Unchanged: these tests call `render::table` to check grouping, hidden runs and notes, not the In step time.
  - `crates/adlc-next/tests/it/dashboard.rs`

Test: `crates/adlc-gate/tests/it/gate_practices.rs`
- Unchanged: its `render` is a gate helper that has nothing to do with the dashboard.
  - `crates/adlc-gate/tests/it/gate_practices.rs`

Test: `crates/adlc-packs/tests/it/reconcile_vectors.rs`
- Unchanged: its `render` is a reconcile helper that has nothing to do with the dashboard.
  - `crates/adlc-packs/tests/it/reconcile_vectors.rs`

### Checks

Check 1: `cargo test --offline -p adlc-next --test it dashboard_live::key_lines_put_each_key_in_the_column_of_the_key_above`
Check 2: `cargo test --offline -p adlc-next --test it dashboard_live::an_expanded_run_is_followed_by_a_blank_line_inside_its_group`
Check 3: `cargo test --offline -p adlc-next --test it dashboard_live::the_count_line_shows_counts_and_no_older_hidden_hint`
Check 4: `cargo test --offline -p adlc-next --test it dashboard_live::an_expanded_run_shows_its_status_below_the_request`
Check 5: `cargo test --offline -p adlc-next --test it dashboard_render::in_step_stops_at_the_last_activity_of_a_quiet_run`
Check 6: `cargo test --offline -p adlc-next --test it dashboard_render::in_step_colour_follows_the_active_time_of_a_quiet_run`
Check 7: `cargo test --offline -p adlc-next --test it dashboard_live::an_expanded_run_leaves_out_the_tokens_row_and_keeps_its_places`
Check 8: `cargo test --offline -p adlc-next --test it dashboard_live::a_expands_active_runs_and_only_the_cursor_section_of_failed_and_stopped`
Check 9: `cargo test --offline -p adlc-next --test it dashboard_live::an_expanded_run_starts_its_details_in_the_session_column`
Check 10: `cargo test --offline -p adlc-next --test it dashboard_live::an_expanded_run_leaves_its_session_cell_empty`
Check 11: `cargo test --offline -p adlc-next --test it dashboard_live::the_session_id_row_names_the_harness_and_colours_only_its_name`
Check 12: `cargo test --offline -p adlc-next --test it dashboard_live::chat_ages_keep_a_steady_width`
