# Finish the live dashboard's terminal tab

## Intent

The live dashboard's terminal tab should show whether runs wait for you, failed or still work. It should read `ADLC dashboard` and show the Mentimeter icon in iTerm2. See [issue #2749](https://github.com/mentimeter/adlc-next/issues/2749).

## Done when

1. The tab status names the first group that has runs: waiting, new failure, working, idle. With no open runs it is cleared. The label counts only that group, in singular or plural form.
2. A failed or stalled run stops counting as a new failure after a key press in the dashboard, or after any run starts later than the failure.
3. The dashboard sends each run's status before the whole-tab status, and a spinner while any run waits or works. It sends both only when they change, again after it returns from another program, and clears both on quit.
4. The tab title reads `ADLC dashboard`, after the state prefix that the title has today. The title reaches both the tab and the window.
5. On macOS, setup adds the Mentimeter icon entries and image to the iTerm2 folder. It keeps every other entry. It leaves alone, and says so, a file that is not a JSON object or is a symbolic link.
6. Uninstall removes only the icon entries and the image that setup added.

## Behavior choices

- A run's own status is never more urgent than the whole-tab status, so a failure seen earlier shows as idle in its run's status.
- The title prefix still counts failed and stalled runs after a key press. Only the tab status drops them.
- Setup adds the icon only when the iTerm2 settings folder already exists. Setup says in one line that the icon shows after iTerm2 restarts.

## Out of scope

- A tab icon in terminals other than iTerm2.
- The icon in tabs where a harness session runs.
- `disable`: it keeps the icon.

## Changed tests

- `crates/adlc-next/tests/dashboard/dashboard_render.rs`: the tab title rows expect `ADLC dashboard`.

---

## Appendix

### Links

- [`crates/adlc-core/src/dashboard/render.rs`](https://github.com/mentimeter/adlc-next/blob/bd97979ee034fa5f688c308c3726fe4f9c016f5e/crates/adlc-core/src/dashboard/render.rs#L695-L712): `tab_title`. Changes its text; the new report function goes next to it.
- [`crates/adlc-core/src/dashboard/live.rs`](https://github.com/mentimeter/adlc-next/blob/bd97979ee034fa5f688c308c3726fe4f9c016f5e/crates/adlc-core/src/dashboard/live.rs#L245-L289): `enter` and `leave` with the title stack. Changes.
- [`crates/adlc-core/src/dashboard/live.rs`](https://github.com/mentimeter/adlc-next/blob/bd97979ee034fa5f688c308c3726fe4f9c016f5e/crates/adlc-core/src/dashboard/live.rs#L619-L666): the title write, key handling, `Action::Open` and `Action::Resume`. Changes.
- [`crates/adlc-core/src/dashboard/mod.rs`](https://github.com/mentimeter/adlc-next/blob/bd97979ee034fa5f688c308c3726fe4f9c016f5e/crates/adlc-core/src/dashboard/mod.rs#L38-L38): `STALL_AFTER`. Read only.
- [`crates/adlc-core/src/dashboard/starting.rs`](https://github.com/mentimeter/adlc-next/blob/bd97979ee034fa5f688c308c3726fe4f9c016f5e/crates/adlc-core/src/dashboard/starting.rs#L56-L60): a starting row already sets `times.started` from `started_at`. Read only.
- [`crates/adlc-core/src/harness_setup.rs`](https://github.com/mentimeter/adlc-next/blob/bd97979ee034fa5f688c308c3726fe4f9c016f5e/crates/adlc-core/src/harness_setup.rs#L247-L388): `setup_inner` and `uninstall`. Changes.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/bd97979ee034fa5f688c308c3726fe4f9c016f5e/docs/contract.md?plain=1#L13624-L13629): the tab title rules. Changes.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/bd97979ee034fa5f688c308c3726fe4f9c016f5e/docs/contract.md?plain=1#L11342-L11420): setup and uninstall. Changes.
- [`apps/site/src/assets/logo-light.svg`](https://github.com/mentimeter/adlc-next/blob/bd97979ee034fa5f688c308c3726fe4f9c016f5e/apps/site/src/assets/logo-light.svg): the three-shape mark the icon image is drawn from. Read only.
- [`crates/adlc-next/tests/dashboard/dashboard_render.rs`](https://github.com/mentimeter/adlc-next/blob/bd97979ee034fa5f688c308c3726fe4f9c016f5e/crates/adlc-next/tests/dashboard/dashboard_render.rs#L533-L560): tab title table. Changes.
- [`crates/adlc-next/tests/cli/claude_code_setup.rs`](https://github.com/mentimeter/adlc-next/blob/bd97979ee034fa5f688c308c3726fe4f9c016f5e/crates/adlc-next/tests/cli/claude_code_setup.rs#L11-L90): the `Bed` with its own `HOME`. Read for the new setup rows.

### Changes

- `render.rs`: a pure `tab_report(rows, seen_at)` returns the root state (`blocked` with `kind=question`, `error`, `working`, `idle` or `clear`), its label and one child state per open run. A failure time is `times.last_event`, or that plus `STALL_AFTER` when stalled. A failure is new when its time is later than `seen_at` and later than the latest `times.started` of all rows. Children are capped at the root state. `tab_title` returns `ADLC dashboard` in place of `🧭 adlc` and `adlc`. Check 1, Check 2, Check 4.
- `render.rs`: a pure function turns the previous and next report into the bytes to write: `OSC 7501` children (`id=<run>`, base64 `title`), then the root with `app=adlc` and base64 `msg` label, then `OSC 9;4;3` or `OSC 9;4;0`. It writes nothing when nothing changed and sends `state=clear:id=<run>` for runs that left. Check 3.
- `live.rs`: keeps `seen_at`, set to now on any key. Writes the title with `OSC 0`. Writes the report bytes next to the title. `leave` sends `OSC 7501;state=clear` and `OSC 9;4;0` before `CSI 23;0t`. After `Action::Open` and `Action::Resume` it forgets the last report, as it forgets the title. Check 3.
- New `crates/adlc-core/src/iterm_icon.rs`: `install(folder)` and `remove(folder)` on a given folder, so tests run on any OS. `setup` calls `install` on macOS when `~/Library/Application Support/iTerm2/` exists. `uninstall` calls `remove` there. Check 5, Check 6.
- New `crates/adlc-core/assets/graphic_mentimeter.png`: a 64×64 PNG, one alpha level per shape, held in the binary with `include_bytes!`. No check: an image file.
- `docs/contract.md`: the tab status, spinner, title text and the icon step of setup and uninstall. No check: docs.

### Implementation choices

- `install` adds `{"mentimeter": ["adlc-next", "adlc"]}` and `{"mentimeter": "#5769E7"}` only when neither file names `mentimeter`. It keeps key order, as other setup writes do.
- `remove` drops the `mentimeter` entry only when it equals what `install` writes, and the image only when its bytes equal the embedded PNG.
- Clearing on quit lives in `leave`, so a signal or panic also clears.

### Test plan

- Test: `crates/adlc-next/tests/dashboard/dashboard_render.rs`
- Test: `crates/adlc-next/tests/cli/claude_code_setup.rs`
- Unchanged: they read rows, `STALL_AFTER`, `last_event` or the live frame, and the plan changes none of these.
  - `crates/adlc-core/src/dashboard/tests.rs`
  - `crates/adlc-next/tests/dashboard/dashboard.rs`
  - `crates/adlc-next/tests/dashboard/dashboard_live.rs`
- Unchanged: they use `render` names of other crates or modules that the plan does not touch.
  - `crates/adlc-core/src/pull_request_step/test_proof/tests.rs`
  - `crates/adlc-gate/tests/it/gate_practices.rs`
  - `crates/adlc-packs/tests/it/reconcile_vectors.rs`
- Unchanged: `crates/adlc-next/tests/lifecycle/worktree.rs`: it reads only the `Harness` type, which stays.
- Unchanged: their test `HOME` has no iTerm2 folder, so setup and uninstall output stays the same.
  - `crates/adlc-next/tests/cli/claude_code_lifecycle.rs`
  - `crates/adlc-next/tests/cli/opencode_lifecycle.rs`
- The report rows cover each group, singular and plural labels, `1 failed, 1 stalled`, and both rules that end a new failure. The escape rows cover child order, no write when unchanged, and the spinner. The icon rows cover no file, other entries, `mentimeter` present, not JSON, a symbolic link, and uninstall.

### Checks

Check 1: `cargo nextest run -p adlc-next --test dashboard tab_report_picks_the_first_group`
Check 2: `cargo nextest run -p adlc-next --test dashboard tab_report_ends_a_new_failure`
Check 3: `cargo nextest run -p adlc-next --test dashboard tab_escapes`
Check 4: `cargo nextest run -p adlc-next --test dashboard tab_title`
Check 5: `cargo nextest run -p adlc-next --test cli iterm_icon_install`
Check 6: `cargo nextest run -p adlc-next --test cli iterm_icon_uninstall`
