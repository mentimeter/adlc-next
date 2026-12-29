# Wake the pull request feedback wait only for new work

## Intent

After a run finishes in OpenChamber, the pull request feedback wait wakes the chat when checks pass with nothing new. The woken agent then posts the finished message and findings a second time. Each wake costs a model turn. The wait also keeps polling after the pull request is merged or closed. See [issue #3106](https://github.com/mentimeter/adlc-next/issues/3106).

## Done when

1. A table row in the service tests shows that settled checks with no new item and no conflict give `fired: false`.
2. A table row shows that settled checks with a failing check give `fired: true`.
3. A table row shows that a merged or closed pull request ends the wait without a wake.
4. An engine test shows that a second `next` on the same finished run is `quiet`, with no finished message and no finding cards. The first `next` is unchanged.

## Behavior choices

- The finished message counts as shown when any reply gives it to the chat, the reply to `done` included. So the first wake after the run finishes is already quiet.
- A changed finished message shows again, for example after new findings. Another chat still gets the full message once.
- The quiet reply still tells the agent to link the pull request and start the wait again. So a real wake can start the next wait.
- The quiet reply does not stop the agent from reporting what a wake brought, such as a failing check.

## Out of scope

- `status` still shows the findings when the owner asks.
- The poll interval and the GitHub calls of each check stay as they are.
- The child run wait stays as it is.

## Changed tests

- `apps/openchamber/test/service.test.ts`: new rows for quiet settling, a failing check, and a merged or closed pull request.
- `crates/adlc-next/tests/build/pull_request_step.rs`: a new table test for the finished message in one chat and in another chat.

---

## Appendix

### Links

- [`apps/openchamber/service/main.ts`](https://github.com/mentimeter/adlc-next/blob/1ab708bed1019955a606b3240849f941d392be94/apps/openchamber/service/main.ts#L854-L877): `checkPrFeedback` fires on `settled`; it never returns `complete`. Changes.
- [`apps/openchamber/service/main.ts`](https://github.com/mentimeter/adlc-next/blob/1ab708bed1019955a606b3240849f941d392be94/apps/openchamber/service/main.ts#L811-L820): `feedbackSummary` names `checks settled`. Kept.
- [`apps/openchamber/package.json`](https://github.com/mentimeter/adlc-next/blob/1ab708bed1019955a606b3240849f941d392be94/apps/openchamber/package.json#L165): the wait description says "or its checks settle". Changes. `engines.openchamber` is `>=2.12.0`, which supports `complete`.
- [`apps/openchamber/README.md`](https://github.com/mentimeter/adlc-next/blob/1ab708bed1019955a606b3240849f941d392be94/apps/openchamber/README.md?plain=1#L75-L77): the same sentence. Changes.
- [`apps/openchamber/build/service/main.js`](https://github.com/mentimeter/adlc-next/blob/1ab708bed1019955a606b3240849f941d392be94/apps/openchamber/build/service/main.js): committed build output; CI diffs it against the source. Rebuilt.
- [`crates/adlc/src/engine/dispatch.rs`](https://github.com/mentimeter/adlc-next/blob/1ab708bed1019955a606b3240849f941d392be94/crates/adlc/src/engine/dispatch.rs#L2087-L2100): `mark_shown` runs for `next`, `done` and `answer`. Changes.
- [`crates/adlc/src/next_step.rs`](https://github.com/mentimeter/adlc-next/blob/1ab708bed1019955a606b3240849f941d392be94/crates/adlc/src/next_step.rs#L118-L181): `prune_shown` and `mark_shown`, the per-session record to copy. Changes.
- [`crates/adlc/src/state.rs`](https://github.com/mentimeter/adlc-next/blob/1ab708bed1019955a606b3240849f941d392be94/crates/adlc/src/state.rs#L764-L772): `shown_questions` in `RunState`. Changes.
- [`crates/adlc/src/engine/packet.rs`](https://github.com/mentimeter/adlc-next/blob/1ab708bed1019955a606b3240849f941d392be94/crates/adlc/src/engine/packet.rs#L182-L290): `packet_body` builds the finished message and findings. Kept.
- [`crates/adlc/src/openchamber.rs`](https://github.com/mentimeter/adlc-next/blob/1ab708bed1019955a606b3240849f941d392be94/crates/adlc/src/openchamber.rs#L97-L105): `closed_instruction`, the link and wait line. Kept.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/1ab708bed1019955a606b3240849f941d392be94/docs/contract.md?plain=1#L18953-L18966): "OpenChamber links and waits". Changes.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/1ab708bed1019955a606b3240849f941d392be94/docs/contract.md?plain=1#L19145-L19154): "Packet field: `quiet`". Changes.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/1ab708bed1019955a606b3240849f941d392be94/docs/contract.md?plain=1#L19219-L19229): "Packet field: `shown`". Kept; the new rule refers to it.
- [`apps/openchamber/test/service.test.ts`](https://github.com/mentimeter/adlc-next/blob/1ab708bed1019955a606b3240849f941d392be94/apps/openchamber/test/service.test.ts#L466-L547): the pr-feedback wait test. Changes.
- [`crates/adlc-next/tests/build/pull_request_step.rs`](https://github.com/mentimeter/adlc-next/blob/1ab708bed1019955a606b3240849f941d392be94/crates/adlc-next/tests/build/pull_request_step.rs#L2268-L2345): `finished_message_names_the_draft_hold`, the setup of a finished run with a pull request. Changes.

### Changes

- `apps/openchamber/service/main.ts`: in `checkPrFeedback`, after a good reply, return `{ id, complete: true }` when `pullRequest.merged` is true or `pullRequest.state` is `closed`. Check this before the first-check seeding. Fire only on fresh items or a new conflict. A settle alone updates the state with `fired: false`. When a fire happens and checks just settled, the summary still says `checks settled`. Check 1, Check 2, Check 3.
- `apps/openchamber/package.json`, `apps/openchamber/README.md`: drop "or its checks settle"; add that the wait ends when the pull request is merged or closed. No check: docs.
- `apps/openchamber/build/service/main.js`: `bun run build` in `apps/openchamber`. No check: generated.
- `crates/adlc/src/state.rs`, `crates/adlc/src/engine/start.rs`: add `RunState.shown_finished`, a list of `{session, hash}`, serde `shownFinished`, default empty, skipped when empty. Check 4.
- `crates/adlc/src/next_step.rs`: add `mark_finished(st, session, reply)`. When the reply is `ok`, the run is finished and `step` is null, hash the instruction. If the same session has the same hash, set `quiet: true` and replace the instruction. The new text says the owner already has the finished message and findings, to show them again only if asked, and to report only what a wake brought. Append the OpenChamber line again when `openchamber::packet_instruction` gives one. Otherwise record the pair, replacing an older pair of that session. Check 4.
- `crates/adlc/src/engine/dispatch.rs`: call `mark_finished` next to `mark_shown` for `next` and `done`, not `status`. Make sure the state is saved on a finished run's `next`. Check 4.
- `docs/contract.md`: in "OpenChamber links and waits", say when the wait wakes and that it ends on merge or close. In "Packet field: `quiet`", add the finished-run rule. No check: docs.

### Implementation choices

- A separate record, not `shown_questions`: `prune_shown` drops every id that is not an open question.
- The hash covers the whole finished instruction, so new findings or a new hold show again. The OpenChamber line is the same on each call, so it does not change the hash.

### Test plan

- Test: `apps/openchamber/test/service.test.ts`. Add a `test.each` table, `the pr-feedback wait wakes only for work`, with rows: `settled checks with nothing new stay quiet` (`fired: false`, state `pending: false`); `settled checks with a failing check wake` (`fired: true`); `a merged pull request ends the wait` and `a closed pull request ends the wait` (`complete: true`, no `fired`). The existing test keeps its conflict, comment and no-pull-request parts.
- Test: `crates/adlc-next/tests/build/pull_request_step.rs`. Add `finished_message_reaches_each_session_once`, a table over one finished run with a recorded pull request: `next` in chat A is full; a second `next` in A is `quiet` with no finished message and no finding cards; `next` in chat B is full; `done` then `next` in chat C gives a quiet `next`; `status` in A still has `reviewFindings`.
- Unchanged: `crates/adlc-next/tests/lifecycle/full_lifecycle.rs`: the finished reply to `done` keeps its text.
- Unchanged: `crates/adlc-next/tests/lifecycle/typescript_lifecycle.rs`: its `packet_instruction` is a local helper for open steps.
- Unchanged: `crates/adlc-next/tests/planning/planning.rs`: `answered_shown_questions` covers planner questions, which keep their record.
- Unchanged: these read review packets, not the finished packet:
  - `crates/adlc-next/tests/review/review.rs`
  - `crates/adlc-review/tests/it/binary_files.rs`
  - `crates/adlc-review/tests/it/external_packs.rs`
  - `crates/adlc-review/tests/it/harness.rs`
  - `crates/adlc-review/tests/it/round.rs`
  - `crates/adlc-review/tests/it/scrub.rs`
  - `crates/adlc-review/tests/it/team_rules.rs`
  - `crates/adlc-review/tests/support/lint_packet.rs`
- CI runs `bun run typecheck`, the build diff and `bun x openchamber-guest-check .`.

### Checks

Check 1: `bun test apps/openchamber/test/service.test.ts -t "settled checks with nothing new"`
Check 2: `bun test apps/openchamber/test/service.test.ts -t "settled checks with a failing check"`
Check 3: `bun test apps/openchamber/test/service.test.ts -t "pull request ends the wait"`
Check 4: `cargo nextest run -p adlc-next finished_message_reaches_each_session_once`
