# Give card titles more room and calm the phase rail

## Intent

ADLC board cards in OpenChamber are hard to read in a narrow window. The Unread chip takes room from the card title, and a skipped phase makes the phase rail look broken. The owner picked each fix from mockups in the chat. It has no issue.

## Done when

1. An unread ADLC board card shows an amber dot, labelled "Unread" for screen readers, before its title. The Unread chip is no longer in the title row.
2. A kit card whose only chip is Unread shows the same dot before its title. A kit card with other chips keeps Unread among them.
3. The phase rail keeps four slots. A skipped phase is a thin line: in the done tone after the run passed it, muted while it is ahead.
4. The run's bottom row has no hover tooltip. The rail keeps its screen-reader label.

## Behavior choices

- Dot before title: an amber dot shows Unread, not a chip.
- Thin line in run tone: a skipped phase keeps its slot, so every phase rail keeps four slots.
- No tooltip on the phase rail. The bottom text already names the phase and the time.
- Keeps: the Unread filter button in the board header looks and works as before.

## Out of scope

- The Unread filter button in the board header. The owner asked to keep it as it is.
- Other parts of the card, such as the meta line, the reason and the pull request row.
- Work on `main`. The owner asked to keep the work on its own branch.

## Known gaps

None.

## Quality repairs

- Outcome 1: a test that an unread card renders the dot before the title and no Unread chip.
- Outcome 2: tests for a kit card with only Unread and with other chips.
- Outcome 3: a test that a skipped phase ahead of the run stays muted.
- Outcome 4: the existing rail tone test also checks the rail's screen-reader label.

## Changed tests

- `apps/openchamber/test/model.test.ts`: the rail tests expect the skipped tone and no tooltip; new unread dot and muted skipped phase tests.
- `apps/openchamber/test/kit.test.ts`: new tests for the unread dot on a kit card. The commit did not change this file.

---

## Appendix

### Links

None.

### Changes

- [`apps/openchamber/src/shared/card-view.ts`](https://github.com/mentimeter/adlc-next/blob/b57ed1b1efbf4caccb3b5caf6c67729d18847462/apps/openchamber/src/shared/card-view.ts#L44-L46): the unread dot goes before the title. Check 1.
- [`apps/openchamber/kit/card.ts`](https://github.com/mentimeter/adlc-next/blob/b57ed1b1efbf4caccb3b5caf6c67729d18847462/apps/openchamber/kit/card.ts#L40-L58): an Unread-only card shows the dot before the title. Check 2.
- [`apps/openchamber/kit/tokens.css`](https://github.com/mentimeter/adlc-next/blob/b57ed1b1efbf4caccb3b5caf6c67729d18847462/apps/openchamber/kit/tokens.css#L107-L109): adds the `.ct-unread-dot` style. [Line 240](https://github.com/mentimeter/adlc-next/blob/b57ed1b1efbf4caccb3b5caf6c67729d18847462/apps/openchamber/kit/tokens.css#L240-L240) drops `.ct-chip-top`. Check 1.
- [`apps/openchamber/src/shared/model.ts`](https://github.com/mentimeter/adlc-next/blob/b57ed1b1efbf4caccb3b5caf6c67729d18847462/apps/openchamber/src/shared/model.ts#L227-L243): a skipped phase takes the done tone once passed. Check 3.
- [`apps/openchamber/src/shared/app.ts`](https://github.com/mentimeter/adlc-next/blob/b57ed1b1efbf4caccb3b5caf6c67729d18847462/apps/openchamber/src/shared/app.ts#L738-L738): `.adlc-seg-skipped` is a thin line. Check 3.
- [`apps/openchamber/src/shared/model.ts`](https://github.com/mentimeter/adlc-next/blob/b57ed1b1efbf4caccb3b5caf6c67729d18847462/apps/openchamber/src/shared/model.ts#L183-L191): removes `RAIL_MEANING` and `PhaseRail.tooltip`. [`card-view.ts`](https://github.com/mentimeter/adlc-next/blob/b57ed1b1efbf4caccb3b5caf6c67729d18847462/apps/openchamber/src/shared/card-view.ts#L32-L32) drops the `title` attribute. Check 4.
- `apps/openchamber/ui/page/main.js` and `apps/openchamber/ui/panel/main.js`: bundles rebuilt from the sources above. No check: build output.

### Implementation choices

- The board renders cards with `renderCardView`; the kit's `renderCard` changes too, so both card styles agree. Earlier changes also edited the kit copy.
- The dot is `role="img"` with `aria-label` and `title`, so screen readers still announce Unread.

### Test plan

- Repair tests go into the existing `calm board cards` block of `model.test.ts` and a new `kit card unread` block of `kit.test.ts`.

### Checks

Check 1: `bun test apps/openchamber/test/model.test.ts -t 'unread card shows a dot before the title'`
Check 2: `bun test apps/openchamber/test/kit.test.ts -t 'kit card unread'`
Check 3: `bun test apps/openchamber/test/model.test.ts -t 'phase rail'`
Check 4: `bun test apps/openchamber/test/model.test.ts -t 'rail tone follows the run state'`
