# Pulse the unread dot slowly

## Intent

The amber unread dot on ADLC board cards in OpenChamber is easy to miss on a busy board. The owner wants it to pulse slowly, so an unread card draws the eye in a subtle way, not a party. It follows the dot from [#3064](https://github.com/mentimeter/adlc-next/pull/3064).

## Done when

1. The unread dot fades from full colour to about half and back, slowly and without end, with an `ease-in-out` curve every 3.2 seconds.
2. When the system asks for reduced motion, the dot stays still.
3. The page and panel bundles carry the same dot rules as the shared kit styles.

## Behavior choices

- The fade changes only opacity. The dot keeps its size, place and amber colour, so the card layout does not move.
- The speed is 3.2 seconds, which the owner asked for after a 2.4-second fade looked too quick.
- Only the unread dot pulses. Other card parts and chips keep their current look.

## Out of scope

- When a card counts as unread, and when the dot shows instead of the Unread chip.
- A pulse on the Unread chip in cards with other chips.
- The Control Tower copy of the kit outside this extension.

## Known gaps

None.

## Quality repairs

- A test that reads the kit styles and checks the slow fade. Outcome 1.
- A test that checks the reduced-motion rule. Outcome 2.
- A test that checks that the page and panel bundles carry these rules. Outcome 3.

## Changed tests

- `apps/openchamber/test/kit.test.ts`: the `kit card unread` group gains tests for the fade, the reduced-motion rule and the bundles.

---

## Appendix

### Links

- [`apps/openchamber/kit/tokens.css`](https://github.com/mentimeter/adlc-next/blob/9fde64669d252d7fcac3513fac09ab8d830e1569/apps/openchamber/kit/tokens.css#L109-L110): the `.ct-unread-dot` rule that gains the animation.
- [`apps/openchamber/src/shared/app.ts`](https://github.com/mentimeter/adlc-next/blob/9fde64669d252d7fcac3513fac09ab8d830e1569/apps/openchamber/src/shared/app.ts#L3-L3): the app imports the kit styles as text into both bundles.
- [`apps/openchamber/test/kit.test.ts`](https://github.com/mentimeter/adlc-next/blob/9fde64669d252d7fcac3513fac09ab8d830e1569/apps/openchamber/test/kit.test.ts#L89-L118): the `kit card unread` tests.

### Changes

- `apps/openchamber/kit/tokens.css`: `.ct-unread-dot` gets `animation: ct-unread-pulse 3.2s ease-in-out infinite`; a new `@keyframes ct-unread-pulse` goes from opacity 1 to 0.45 at 50% and back; a `prefers-reduced-motion: reduce` media rule sets the dot's animation to `none`. Checks 1 and 2.
- `apps/openchamber/ui/page/main.js`: rebuilt bundle with the new rules. Check 3.
- `apps/openchamber/ui/panel/main.js`: rebuilt bundle with the new rules. Check 3.
- `apps/openchamber/test/kit.test.ts`: the repair tests. Checks 1, 2 and 3.

### Test plan

- Test: `apps/openchamber/test/kit.test.ts`, three new tests in `kit card unread` that read `kit/tokens.css` as text:
  - `the unread dot fades slowly`: the `.ct-unread-dot` rule names `ct-unread-pulse`, `3.2s`, `ease-in-out` and `infinite`; the keyframes hold opacity 1 at 0% and 100%, and 0.45 at 50%;
  - `the unread dot stays still under reduced motion`: a `prefers-reduced-motion: reduce` block sets `.ct-unread-dot` to `animation: none`;
  - `the bundles carry the unread dot rules`: `ui/page/main.js` and `ui/panel/main.js` each contain the dot, keyframes and reduced-motion rules from `kit/tokens.css`.
- Unchanged: `apps/openchamber/test/model.test.ts`: it checks the dot markup, which does not change.

### Checks

Check 1: `bun test apps/openchamber/test/kit.test.ts -t "the unread dot fades slowly"`
Check 2: `bun test apps/openchamber/test/kit.test.ts -t "the unread dot stays still under reduced motion"`
Check 3: `bun test apps/openchamber/test/kit.test.ts -t "the bundles carry the unread dot rules"`
