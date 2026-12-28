# Search chat transcripts from the board search

## Intent

The board search in the OpenChamber extension matched only card text. Now it also finds runs and chats by what was said in their chats. It uses OpenChamber's own message index, like OpenChamber's sidebar search. No issue is linked.

## Done when

1. A query filters the board only when one of its words has three or more characters. A shorter query shows every card.
2. The service asks OpenChamber's message index for active chats only, at most 100. It returns plain snippets and drops hits with an invalid chat id.
3. The service finds the index port in `OPENCHAMBER_DESKTOP_PORT`, else in OpenChamber's settings file. Without a valid port, transcript search is unavailable.
4. When the index does not answer or answers in an unknown shape, the board shows that search matches titles only.
5. A card that matches only in a transcript stays on the board. Its reason line shows the matching passage, else the number of matches.
6. A hit in a subagent counts for the chat that started it. A hit on any chat of a run counts for the run, with the counts added.
7. An idle chat older than a week shows when its transcript matches. Archived chats never match.
8. A card that the search hides draws no move ghost and no arrival. The move shows again when the search is cleared.

## Behavior choices

- The settings searches still match settings text only.
- The README documents the search and its outside dependency.

## Out of scope

- Hits past the first 100 chats.
- Search in archived chats.

## Known gaps

None.

## Quality repairs

- Move the pure search rules for outcomes 1 and 3 to 7 into small exported functions, and add table rows for them. The board and the service behave the same.
- Add index rows for an unknown answer shape and for a body that is not JSON.

## Changed tests

- `apps/openchamber/test/model.test.ts`: rows for run hits, plus the repair rows for the search rules.
- `apps/openchamber/test/service.test.ts`: the `/search` route rows, plus the repair rows for the port and the index answers.
- `apps/openchamber/test/transitions.test.ts`: rows for moves of hidden cards.

## Outside states

- OpenChamber message index — no port in the environment or the settings file: transcript search is unavailable. Test: `apps/openchamber/test/service.test.ts`
- OpenChamber message index — settings file missing or not JSON: transcript search is unavailable. Test: `apps/openchamber/test/service.test.ts`
- OpenChamber message index — answers with a non-2xx status: unavailable, titles only. Test: `apps/openchamber/test/service.test.ts`
- OpenChamber message index — answers that the query is too short: available, no hits. Test: `apps/openchamber/test/service.test.ts`
- OpenChamber message index — answers an unknown status or shape: unavailable. Test: `apps/openchamber/test/service.test.ts`
- OpenChamber message index — body not JSON, no connection or no answer in 8 seconds: unavailable. Test: `apps/openchamber/test/service.test.ts`
- OpenChamber message index — a hit with an invalid chat id: the hit is dropped. Test: `apps/openchamber/test/service.test.ts`

---

## Appendix

### Links

- [`apps/openchamber/service/main.ts`](https://github.com/mentimeter/adlc-next/blob/8d3d4dfbc6e349cdb1b4c08b06fc98b0e6b2e9c9/apps/openchamber/service/main.ts#L488-L500) (changes): transcript search after `markChatRead`; the `/search` route near [L1137](https://github.com/mentimeter/adlc-next/blob/8d3d4dfbc6e349cdb1b4c08b06fc98b0e6b2e9c9/apps/openchamber/service/main.ts#L1137-L1137).
- [`apps/openchamber/src/shared/app.ts`](https://github.com/mentimeter/adlc-next/blob/8d3d4dfbc6e349cdb1b4c08b06fc98b0e6b2e9c9/apps/openchamber/src/shared/app.ts#L1094-L1126) (changes): `listedChats` and `chatModels`; `runSessions` at [L1194-L1200](https://github.com/mentimeter/adlc-next/blob/8d3d4dfbc6e349cdb1b4c08b06fc98b0e6b2e9c9/apps/openchamber/src/shared/app.ts#L1194-L1200), `allModels` at [L1252-L1270](https://github.com/mentimeter/adlc-next/blob/8d3d4dfbc6e349cdb1b4c08b06fc98b0e6b2e9c9/apps/openchamber/src/shared/app.ts#L1252-L1270), `panelModels` at [L1300-L1303](https://github.com/mentimeter/adlc-next/blob/8d3d4dfbc6e349cdb1b4c08b06fc98b0e6b2e9c9/apps/openchamber/src/shared/app.ts#L1300-L1303), `offlineNote` at [L1742](https://github.com/mentimeter/adlc-next/blob/8d3d4dfbc6e349cdb1b4c08b06fc98b0e6b2e9c9/apps/openchamber/src/shared/app.ts#L1742-L1742), the search box at [L1824](https://github.com/mentimeter/adlc-next/blob/8d3d4dfbc6e349cdb1b4c08b06fc98b0e6b2e9c9/apps/openchamber/src/shared/app.ts#L1824-L1824).
- [`apps/openchamber/src/shared/model.ts`](https://github.com/mentimeter/adlc-next/blob/8d3d4dfbc6e349cdb1b4c08b06fc98b0e6b2e9c9/apps/openchamber/src/shared/model.ts#L45-L47) (changes): new exported search rules after `AdlcRun`.
- [`apps/openchamber/src/shared/transitions.ts`](https://github.com/mentimeter/adlc-next/blob/8d3d4dfbc6e349cdb1b4c08b06fc98b0e6b2e9c9/apps/openchamber/src/shared/transitions.ts#L167-L170) (changes): `visibleTransitions`.
- [`apps/openchamber/README.md`](https://github.com/mentimeter/adlc-next/blob/8d3d4dfbc6e349cdb1b4c08b06fc98b0e6b2e9c9/apps/openchamber/README.md?plain=1#L36-L41) (changes): the search item, the proxied routes at [L95-L100](https://github.com/mentimeter/adlc-next/blob/8d3d4dfbc6e349cdb1b4c08b06fc98b0e6b2e9c9/apps/openchamber/README.md?plain=1#L95-L100) and the index note after [L120](https://github.com/mentimeter/adlc-next/blob/8d3d4dfbc6e349cdb1b4c08b06fc98b0e6b2e9c9/apps/openchamber/README.md?plain=1#L118-L120).

### Changes

- `apps/openchamber/service/origin.ts` (new): `desktopOrigin(envPort, settingsText)` returns the loopback origin or null. `Check 3`.
- `apps/openchamber/service/main.ts`: `searchTranscripts` and the `GET /search` route; `openchamberOrigin` calls `desktopOrigin`. `Check 2`, `Check 3`.
- `apps/openchamber/src/shared/model.ts`: export `runSessions`, `runTranscriptHit`, `searchableQuery`, `rollUpTranscriptHits(hits, parents)`, `transcriptReason(hit)`, `chatOnBoard(...)` and `titlesOnlyNotice(...)`. `Check 1`, `Check 4`, `Check 5`, `Check 6`, `Check 7`.
- `apps/openchamber/src/shared/app.ts`: calls those rules; debounced search with a spinner. `Check 1`, `Check 4` to `Check 7`.
- `apps/openchamber/src/shared/transitions.ts`: `visibleTransitions`. `Check 8`.
- `apps/openchamber/build/service/main.js`, `apps/openchamber/ui/page/main.js`, `apps/openchamber/ui/panel/main.js`: rebuilt bundles. No check: generated by `bun run build`.
- `apps/openchamber/README.md`: search and index note. No check: docs.

### Implementation choices

- The frame asks the service 250 ms after typing stops. While an answer is pending, the cards keep the last results and the search box shows a spinner.
- The service caps the query at 200 characters and each snippet at 300, and strips the index's match markers.

### Test plan

- Test: `apps/openchamber/test/model.test.ts`: describes `board search: short queries`, `board search: titles only notice`, `board search: transcript reason` and `board search: older chats`. Rows for `rollUpTranscriptHits` join `run transcript hits`.
- Test: `apps/openchamber/test/service.test.ts`: describe `desktop origin` rows for `desktopOrigin`; `transcript search` rows for unknown shape and non-JSON bodies.
- Test: `apps/openchamber/test/transitions.test.ts`: `moves of filtered cards`.

### Checks

Check 1: `bun test apps/openchamber/test/model.test.ts -t "board search: short queries"`
Check 2: `bun test apps/openchamber/test/service.test.ts -t "transcript search"`
Check 3: `bun test apps/openchamber/test/service.test.ts -t "desktop origin"`
Check 4: `bun test apps/openchamber/test/model.test.ts -t "board search: titles only notice"`
Check 5: `bun test apps/openchamber/test/model.test.ts -t "board search: transcript reason"`
Check 6: `bun test apps/openchamber/test/model.test.ts -t "run transcript hits"`
Check 7: `bun test apps/openchamber/test/model.test.ts -t "board search: older chats"`
Check 8: `bun test apps/openchamber/test/transitions.test.ts -t "moves of filtered cards"`
