# Tidy the live dashboard and stop the In step clock of quiet runs

## Intent

The live dashboard has layout faults and a misleading In step time. Key lines do not line up, expanded runs touch each other, and a hint adds noise. In step keeps counting after a run goes quiet, showing 13h or 21h for runs that stopped long ago. This change fixes these and adds a Status line.

## Done when

1. The second key line puts each key in the column of the key above it, such as `m message` under `v read`.
2. An expanded run is followed by a blank line before the next run of its group.
3. The count line no longer says how many older runs are hidden.
4. An expanded run shows a Status line below Request: state emoji, phase, run time and time in step.
5. In step stops at a run's last activity when the run is idle, stalled, failed, stopped or abandoned. A run that waits for you stops where the wait began.
6. The In step colour follows this time, so a quiet run no longer turns red from old wall time. (added by the planning agent)

## Behavior choices

- A done run keeps its In step time. Its Status line shows no time in step.
- A run with no phase, and a request not yet saved, show no Status line.
- Earlier waits on you are also left out of In step.
- Only the older-hidden hint goes. `A hides older runs` stays.
- A collapsed run and the last run of a group get no blank line.

## Out of scope

- The Run time column and the JSON times.
- A new key. Item 6 asks a question: this repository has no checkpoint feature, and `r` resumes one stopped run.

## Changed tests

- `crates/adlc-next/tests/it/dashboard_render.rs`: the shared fixture sets each row's last activity at the current time, so every state still shows `1m`.
- `crates/adlc-next/tests/it/dashboard_live.rs`: footer expectations gain the key-line padding, and expanded-row line counts gain the blank line.

---

## Appendix

### Links

- [`crates/adlc-core/src/dashboard/render.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-core/src/dashboard/render.rs#L652-L666): changed. `clock_cell` counts from the step start to now for every open state.
- [`crates/adlc-core/src/dashboard/render.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-core/src/dashboard/render.rs#L1086-L1190): changed. The row loop takes the In step time and colour, and adds the blank line after an expanded run.
- [`crates/adlc-core/src/dashboard/render.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-core/src/dashboard/render.rs#L421-L562): changed. `expanded_lines` gains the Status section.
- [`crates/adlc-core/src/dashboard/mod.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-core/src/dashboard/mod.rs#L540-L555): kept. `step_elapsed` already gives the active time of the open step.
- [`crates/adlc-core/src/dashboard/view.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-core/src/dashboard/view.rs#L1637-L1642): changed. The two key lines come from one call.
- [`crates/adlc-core/src/dashboard/view.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-core/src/dashboard/view.rs#L1752-L1832): changed. `key_row` pads each key to a shared column width.
- [`crates/adlc-core/src/dashboard/view.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-core/src/dashboard/view.rs#L1916-L1937): changed. `count_text` drops the older-hidden hint.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/docs/contract.md?plain=1#L12574-L12590): changed. The count line and the key lines.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/docs/contract.md?plain=1#L12597-L12626): changed. The Expanded rows table, its rules and the blank line.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/docs/contract.md?plain=1#L12923-L12930): changed. The In step column rules.
- [`crates/adlc-next/tests/it/dashboard_live.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-next/tests/it/dashboard_live.rs#L632-L676): changed. The footer test.
- [`crates/adlc-next/tests/it/dashboard_render.rs`](https://github.com/mentimeter/adlc-next/blob/44d21889806e207b877f8cca5c924fd62227590c/crates/adlc-next/tests/it/dashboard_render.rs#L27-L125): changed. The shared fixture.

### Changes

- `crates/adlc-core/src/dashboard/render.rs`: `clock_cell` uses `step_elapsed` for every state except Done, so the cell and its colour age stop at the last activity, or at the start of a wait. Check 5, Check 6.
- `crates/adlc-core/src/dashboard/render.rs`: `expanded_lines` adds a Status section after Request. The row loop pushes a blank line after an expanded run that is not last in its group, and counts it in the row's lines, so scrolling still fits. Check 2, Check 4.
- `crates/adlc-core/src/dashboard/view.rs`: the two key lines are built together. Each column takes the wider width of its two keys, and the names drop for both lines at once. `count_text` drops the older-hidden hint. Check 1, Check 3.
- `docs/contract.md`: the count line, key lines, Expanded rows and In step rules match the code. No check: docs.

### Implementation choices

- Status text: `<state emoji> Status: <state> in <phase> (<run time>), in step for <in step>`, such as `🧊 Status: stalled in P4 Build (2h 5m), in step for 41m`. Phase is the step label without the percentage. ASCII mode uses the ASCII state symbol.
- A done run reads `✅ Status: done (1h 30m)`. The text after `in step for` is left out when In step shows `--` or `session gone`.
- The Status line is the last section to give way when the screen is short.
- Both key lines drop the key names together on a narrow screen.

### Test plan

Test: `crates/adlc-next/tests/it/dashboard_live.rs`
- New `key_lines_put_each_key_in_the_column_of_the_key_above`: a table over plain, emoji with cursor moves, and a narrow width, with and without selected runs. Each key of the ADLC line starts in the column of the View key above it.
- New `an_expanded_run_is_followed_by_a_blank_line_inside_its_group`: a table over an expanded run that is first, middle or last in its group, and a collapsed run. Only a run with a successor gets the blank line.
- New `the_count_line_shows_counts_and_no_older_hidden_hint`: a snapshot with 96 hidden runs, with a filter and with selected runs. The count, `selected` and `Esc clears` stay, and `A hides older runs` stays while all runs show.
- New `an_expanded_run_shows_its_status_below_the_request`: a table over working, idle, stalled, failed, stopped, waiting and done rows, with and without emoji.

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
