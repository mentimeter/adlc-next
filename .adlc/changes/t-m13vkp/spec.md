# Show the newest run per chat on the OpenChamber board

## Intent

Two runs can use the same chat. Today the OpenChamber board shows the older stopped run next to the newer live run. Both cards carry the chat title and open the same chat, so the stopped card looks like the live run. The board must show only the run that matters, and chat lookups must act on the live run.

## Done when

1. When a newer run uses the same chat, hide the older stopped or done run from the board (newest by times.started wins). A single run, or an older run in any other state, stays on the board.
2. Chat lookups for the status line and chat actions prefer the open run, else the newest one. An open run is not done, stopped, failed or abandoned.

## Out of scope

- ADLC's own dashboard, run records and stats stay unchanged.
- Runs that only share a leader chat or a watched chat are not grouped. Only the run's own chat counts.

## Changed tests

- `apps/openchamber/test/model.test.ts`: new table rows for the board rule and the chat lookup.

---

## Appendix

### Links

- [`apps/openchamber/src/shared/app.ts`](https://github.com/mentimeter/adlc-next/blob/840e976f4e75cee776236e3066e5e9c86cb771f3/apps/openchamber/src/shared/app.ts#L1224-L1226): `listedRuns()` builds the board's run list. Changes.
- [`apps/openchamber/service/main.ts`](https://github.com/mentimeter/adlc-next/blob/840e976f4e75cee776236e3066e5e9c86cb771f3/apps/openchamber/service/main.ts#L671-L714): `statusView()` and `runForSession()` pick the first run that matches the chat. Changes.
- [`apps/openchamber/src/shared/model.ts`](https://github.com/mentimeter/adlc-next/blob/840e976f4e75cee776236e3066e5e9c86cb771f3/apps/openchamber/src/shared/model.ts#L209-L209): `ARCHIVABLE` lists the finished states. Gets the two new pure helpers.
- [`apps/openchamber/test/model.test.ts`](https://github.com/mentimeter/adlc-next/blob/840e976f4e75cee776236e3066e5e9c86cb771f3/apps/openchamber/test/model.test.ts#L1-L7): pure model tests. Gets the new rows.

### Changes

- `apps/openchamber/src/shared/model.ts`: add an exported pure helper that takes a run list and drops each `stopped` or `done` run whose `session.open` is also the `session.open` of a run with a larger `times.started`. Missing start time counts as 0. Check 1.
- `apps/openchamber/src/shared/model.ts`: add an exported pure helper that picks, from the runs that match a chat, the first run whose state is not in `ARCHIVABLE`, else the run with the largest `times.started`. Check 2.
- `apps/openchamber/src/shared/app.ts`: `listedRuns()` applies the first helper to the shown runs before the archive filter. No check: thin wiring; CI typechecks it.
- `apps/openchamber/service/main.ts`: `statusView()` and `runForSession()` use the second helper over the runs that `runSessions()` matches. `runForSession()` keeps its `shownRun` filter. The service bundle imports the helper from the shared model. No check: thin wiring; CI typechecks it.
- `apps/openchamber/ui` and `apps/openchamber/build`: rebuild with `bun run build`. CI fails when the committed bundles differ from the sources. No check: CI compares them.

### Implementation choices

- The helpers live in the shared model so the board and the service share one rule, and the pure tests can reach them.
- Two runs with the same start time both stay on the board. A run with no chat is never hidden by this rule.
- The board rule runs before the archive filter. A user who archives the newer run does not bring the older run back.

### Test plan

Test: `apps/openchamber/test/model.test.ts`

- Board rule rows: older stopped and newer working; two stopped; older done and newer working; one run; older working and newer stopped; runs in different chats.
- Lookup rows: open run older than a stopped run; two finished runs; no matching run.
- Unchanged: the service end-to-end test does not cover two runs in one chat, and a new end-to-end case adds little over the pure rows.
  `apps/openchamber/test/service.test.ts`
- CI runs `bun run typecheck`, `bun run build`, the bundle diff and `bun test` in `apps/openchamber`.

### Checks

Check 1: `bun --cwd apps/openchamber test test/model.test.ts -t "newest run per chat"`
Check 2: `bun --cwd apps/openchamber test test/model.test.ts -t "chat lookup prefers the open run"`
