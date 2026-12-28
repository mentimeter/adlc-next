# Calmer board cards with a phase bar

## Intent

Board cards in the OpenChamber extension are busy. Each card should show only what matters for its column, with one menu button for every action.

## Done when

1. Every card has one button: the ⋯ menu button.
2. A run's card menu adds Stop and Resume when allowed, then Replay and Why, before its current items. Chat card menus do not change.
3. A run card has no progress bar or percentage. Its bottom row shows a four-segment phase bar for Plan to Review, and "Phase · time".
4. The phase bar colour follows the state: amber needs you, red failed, grey stalled, green done. A tooltip gives the meaning.
5. A Working run card says what the agent does, such as "Writing code".
6. A chat card has no phase bar. Its bottom row shows a chat icon and "Label · time", such as "Permission · 3m". Its meta shows only the repository. A Working chat names the current tool and target.
7. A Needs-you card shows a line icon, no emoji, and only its time in amber.
8. The Needs-you reason uses the run's own wait before the chat form title, in the agreed order.
9. A run with a pull request shows its chip on a second row.

## Behavior choices

- The extension draws the new cards itself. The shared files copied from the sibling extension stay unchanged.
- Every card is at least as tall as a run card with a title, a meta line and a bottom row.
- The menu asks before Stop and Resume, as the buttons do today.

## Out of scope

- The Work Status line.
- Board data only: cards use only the data the board gets today. The R2 mark, the slow-step amber time, check and comment counts, and the change size come in a later change. This change does not add them to ADLC's run list.

## Changed tests

- `apps/openchamber/test/model.test.ts`: progress, action and form-title cases change.
- `apps/openchamber/test/card-menu.test.ts`: the menu gets run items.

---

## Appendix

### Links

- [`apps/openchamber/src/shared/model.ts`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/apps/openchamber/src/shared/model.ts#L123-L206): `runReason` and `runModel` build the reason, progress, actions and archive button. Changes.
- [`apps/openchamber/src/shared/model.ts`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/apps/openchamber/src/shared/model.ts#L280-L311): `chatModel`. Changes.
- [`apps/openchamber/src/shared/card-menu.ts`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/apps/openchamber/src/shared/card-menu.ts#L1-L77): fixed five menu items. Changes.
- [`apps/openchamber/src/shared/board-view.ts`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/apps/openchamber/src/shared/board-view.ts#L24-L31): calls the shared `renderCard`. Changes.
- [`apps/openchamber/src/shared/app.ts`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/apps/openchamber/src/shared/app.ts#L436-L520): menu opening and items. Changes.
- [`apps/openchamber/src/shared/app.ts`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/apps/openchamber/src/shared/app.ts#L1509-L1528): `allModels` passes the form title and arms the archive button. Changes.
- [`apps/openchamber/src/shared/app.ts`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/apps/openchamber/src/shared/app.ts#L2211-L2213): panel cards. Changes.
- [`apps/openchamber/kit/card.ts`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/apps/openchamber/kit/card.ts#L34-L121): shared card renderer. Unchanged.
- [`crates/adlc-signals/src/steps.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc-signals/src/steps.rs#L68-L90): step-to-phase table. Unchanged; the rail follows it.
- [`apps/openchamber/README.md`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/apps/openchamber/README.md?plain=1#L21-L77): describes card buttons and progress bar. Changes.

### Changes

- `model.ts`: add `planReview` and `steps` to `AdlcRun`. `runModel` drops `contextPct`, `live`, `actions` and `archive`, and adds a bottom-row model: rail segments with tones, phase name, step time (`inStep`), tooltip, pull request chip. `runReason` follows D9 and a step-to-words map for Working. `chatModel` adds the bottom row, a repository-only meta and the tool reason. Check 3, 4, 5, 6, 7, 8, 9.
- New `apps/openchamber/src/shared/card-view.ts`: draws a card from the model with the ⋯ button (`data-act="card-menu"`), the rail and the rows. `board-view.ts` and panel cards call it. Check 1.
- `card-menu.ts`: `buildCardMenu` takes the run's abilities and adds Stop, Resume, Replay and Why. `app.ts` opens the menu from the ⋯ button and sends run items to the existing `stop`, `resume`, `replay` and `why` handlers. Check 2.
- `app.ts` CSS: rail, rows, amber time and minimum card height. No check: layout, checked by eye.
- `README.md`: describe the new cards. No check: docs.

### Implementation choices

- Phases: Plan is P1, Test is P3, Build is P4, Review is P5. A Test segment of a run without test steps is drawn as skipped.
- Done cards show "Done · " and the run time.

### Test plan

- Test: `apps/openchamber/test/model.test.ts`
- Test: `apps/openchamber/test/card-menu.test.ts`
- Unchanged: `apps/openchamber/test/kit.test.ts`: the shared kit renderer does not change.
- Unchanged: `apps/openchamber/test/transitions.test.ts`: it checks the shelf, ghost and card titles, which stay; it calls `runModel` only to build cards.
- CI tools: `bun run typecheck` and `bun run build` in `apps/openchamber`.

### Checks

Check 1: `bun test apps/openchamber/test -t "only button is the card menu"`
Check 2: `bun test apps/openchamber/test -t "card menu lists run actions"`
Check 3: `bun test apps/openchamber/test -t "run card bottom row shows the phase rail"`
Check 4: `bun test apps/openchamber/test -t "rail tone follows the run state"`
Check 5: `bun test apps/openchamber/test -t "working run says what the agent does"`
Check 6: `bun test apps/openchamber/test -t "chat card bottom row"`
Check 7: `bun test apps/openchamber/test -t "needs-you card shows a line icon and an amber time"`
Check 8: `bun test apps/openchamber/test -t "needs-you reason prefers the run wait"`
Check 9: `bun test apps/openchamber/test -t "pull request chip sits on a second row"`
