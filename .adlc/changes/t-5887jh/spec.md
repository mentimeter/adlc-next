# Disable card menu items that need the chat when a run's chat is gone

## Intent

On the run board, a card can show "session gone": the run's chat no longer exists in OpenChamber. Its menu still offers Rename and Export JSON, which cannot work without that chat. These items must show as disabled, with a short reason, so that nobody tries them.

## Done when

1. On a run card whose chat is gone, the menu shows Rename and Export JSON as disabled, with the hint "This run's chat is gone".
2. On a run card whose chat is gone, Stop, Resume, Replay, Why, Copy session ID, Archive and Delete stay enabled.
3. On a run card whose chat is live, every menu item stays enabled, as before.

## Behavior choices

- A click or Enter on a disabled item closes the menu and shows its hint as a message. It does not open the rename dialog and does not export. No new test: this path needs a browser host; the board app has no test harness for it.
- Copy session ID stays enabled for a gone chat, because it only copies the stored ID. The owner chose "Keep it enabled" (D1).
- Archive and Delete keep their present behavior for a gone chat: they remove the card from the board.

## Out of scope

- Chat cards. They show only chats that OpenChamber lists, so their chat is never gone.
- The card's own click, which already does not open a gone chat.
- The dashboard in the browser, which has no card menu.
- A chat that goes away while the menu is open. The menu reads the chat state when it opens; a later rename shows OpenChamber's error.

## Changed tests

- `apps/openchamber/test/card-menu.test.ts`: new table rows for a run with a gone chat and a run with a live chat.

## Outside states

- OpenChamber chat — live: every menu item is enabled. Test: `apps/openchamber/test/card-menu.test.ts`
- OpenChamber chat — gone: Rename and Export JSON are disabled; the other items stay enabled. Test: `apps/openchamber/test/card-menu.test.ts`
- OpenChamber chat — none recorded for the run: Rename, Export JSON and Copy session ID are disabled, as before. Test: `apps/openchamber/test/card-menu.test.ts`

---

## Appendix

### Links

- [`apps/openchamber/src/shared/card-menu.ts`](https://github.com/mentimeter/adlc-next/blob/fba9246d54b927210b7913559c85c5ce7de3f128/apps/openchamber/src/shared/card-menu.ts#L2-L3) — `CardMenuAbilities`; changes.
- [`apps/openchamber/src/shared/card-menu.ts`](https://github.com/mentimeter/adlc-next/blob/fba9246d54b927210b7913559c85c5ce7de3f128/apps/openchamber/src/shared/card-menu.ts#L29-L37) — `MENU_ITEMS` and the `needsChat` flag; changes.
- [`apps/openchamber/src/shared/card-menu.ts`](https://github.com/mentimeter/adlc-next/blob/fba9246d54b927210b7913559c85c5ce7de3f128/apps/openchamber/src/shared/card-menu.ts#L55-L75) — `buildCardMenu` sets `aria-disabled`; changes.
- [`apps/openchamber/src/shared/app.ts`](https://github.com/mentimeter/adlc-next/blob/fba9246d54b927210b7913559c85c5ce7de3f128/apps/openchamber/src/shared/app.ts#L444-L449) — `openCardMenuFor` passes the abilities; changes.
- [`apps/openchamber/src/shared/app.ts`](https://github.com/mentimeter/adlc-next/blob/fba9246d54b927210b7913559c85c5ce7de3f128/apps/openchamber/src/shared/app.ts#L486-L512) — `runCardMenuItem`; changes.
- [`apps/openchamber/src/shared/app.ts`](https://github.com/mentimeter/adlc-next/blob/fba9246d54b927210b7913559c85c5ce7de3f128/apps/openchamber/src/shared/app.ts#L614-L622) — `archiveCard` already hides a gone run; unchanged.
- [`apps/openchamber/src/shared/app.ts`](https://github.com/mentimeter/adlc-next/blob/fba9246d54b927210b7913559c85c5ce7de3f128/apps/openchamber/src/shared/app.ts#L1505-L1508) — `canOpenChat` already skips a gone chat; unchanged.
- [`apps/openchamber/test/card-menu.test.ts`](https://github.com/mentimeter/adlc-next/blob/fba9246d54b927210b7913559c85c5ce7de3f128/apps/openchamber/test/card-menu.test.ts#L40-L72) — run menu tests; gains rows.

### Changes

- `card-menu.ts`: add `sessionGone?: boolean` to `CardMenuAbilities`. Add a `needsLiveChat` flag on Rename and Export JSON. In `buildCardMenu`, when `abilities?.sessionGone` is true and the item has `needsLiveChat`, set `aria-disabled="true"` and `title = "This run's chat is gone"`. The empty-session rule keeps its own title. Check 1, Check 2, Check 3.
- `app.ts` `openCardMenuFor`: pass `sessionGone: run.session?.gone === true` with `canStop` and `canResume`. Check 1.
- `app.ts` `runCardMenuItem`: when the item has `aria-disabled="true"`, close the menu, toast the item's `title`, render, and return before any action. No check: needs a browser host.
- `ui/page/main.js` and `ui/panel/main.js`: rebuild with `bun run build` in `apps/openchamber`. No check: build output.

### Implementation choices

- Keep the gone state in the abilities object, so that `cardMenuSession` and Copy session ID keep the stored ID.

### Test plan

Test: `apps/openchamber/test/card-menu.test.ts`

- Add a `test.each` table named "card menu for a run with a gone chat" or similar, with rows whose names hold the Check filters: "gone chat disables Rename and Export JSON", "gone chat keeps the other items enabled", "live chat keeps every item enabled". Each row builds `buildCardMenu(doc, 'T-1', 'ses_run', { canStop: true, canResume: true, sessionGone })` and reads `aria-disabled` and `title` per item.
- Unchanged: they read `canStop` and `canResume` from run data; the plan does not change those fields or how the model sets them.
  - `apps/openchamber/test/model.test.ts`
  - `apps/openchamber/test/service.test.ts`
- CI runs `bun test` in `apps/openchamber` and `tsc --noEmit`.

### Checks

Check 1: `bun test apps/openchamber/test/card-menu.test.ts -t "gone chat disables Rename and Export JSON"`
Check 2: `bun test apps/openchamber/test/card-menu.test.ts -t "gone chat keeps the other items enabled"`
Check 3: `bun test apps/openchamber/test/card-menu.test.ts -t "live chat keeps every item enabled"`
