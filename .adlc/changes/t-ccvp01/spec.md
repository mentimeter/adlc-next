# Keep a run attached to its chat

## Intent

The OpenChamber board showed a working chat as Done. A shell call took the run over as `cli`, the snapshot lost the run's chat, and a finished run won the shared chat. A run must stay attached to its chat, and an open run must win a shared chat.

## Done when

1. Under OpenCode, a shell call without a session acts as the calling chat. Without OpenCode's session variable it acts as `cli`, and a named session still wins.
2. When a run's holder is `cli`, the snapshot opens the run's root chat. When the root is `cli` too, use the start chat (D5). The run's chat list always holds the root chat.
3. When a finished run and an open run share a chat, the chat's Work Status shows the open run.
4. A finished card whose chat an open run uses shows the run's request text, not the chat's live title (D6).
5. A card whose run has `cli` as its open chat opens the run's own chat from its chat list.

## Behavior choices

- A person at a terminal can still take over a run (D2). A terminal without OpenCode's session variable stays `cli`.
- A shell that OpenCode or OpenChamber opens for a person, with the chat's session id: calls there act as that chat (D4).
- A session taken from the environment does not count as a named session. So `stop` keeps its terminal rules.

## Out of scope

- A shell guard that denies agent shell calls to `adlc-next` under OpenCode (D3).
- Changes to how a run adopts a new holder, or to when `next` moves the root chat.
- Sidebar marks for chats. The extension no longer sets them.
- Saving a run's last chat title when it finishes.
- OpenCode versions without the session variable. Where it is unset, the call stays `cli`.

## Changed tests

- `crates/adlc-next/tests/cli/cli.rs`: session default rows.
- `crates/adlc-next/tests/dashboard/dashboard.rs`: open chat rows for a `cli` holder.
- `crates/adlc-next/tests/dashboard/dashboard_web.rs`: chat lists hold the root chat.
- `apps/openchamber/test/service.test.ts`: an open run wins a shared chat.
- `apps/openchamber/test/model.test.ts`: a finished card on a shared chat, and a card for a `cli` holder.

---

## Appendix

### Links

- [`crates/adlc-next/src/cli.rs`](https://github.com/mentimeter/adlc-next/blob/63a4224b09dba1854400ce20e3c3e974b7a44ce4/crates/adlc-next/src/cli.rs#L113-L114) and [L658-L685](https://github.com/mentimeter/adlc-next/blob/63a4224b09dba1854400ce20e3c3e974b7a44ce4/crates/adlc-next/src/cli.rs#L658-L685): the session default, changed.
- [`crates/adlc-next/src/verbs.rs`](https://github.com/mentimeter/adlc-next/blob/63a4224b09dba1854400ce20e3c3e974b7a44ce4/crates/adlc-next/src/verbs.rs#L694-L694): help text for the default, changed.
- [`crates/adlc/src/engine/dispatch.rs`](https://github.com/mentimeter/adlc-next/blob/63a4224b09dba1854400ce20e3c3e974b7a44ce4/crates/adlc/src/engine/dispatch.rs#L1427-L1431): adoption before the step check, unchanged.
- [`crates/adlc/src/dashboard/mod.rs`](https://github.com/mentimeter/adlc-next/blob/63a4224b09dba1854400ce20e3c3e974b7a44ce4/crates/adlc/src/dashboard/mod.rs#L759-L811): open session and watch list, changed.
- [`crates/adlc/src/dashboard/web.rs`](https://github.com/mentimeter/adlc-next/blob/63a4224b09dba1854400ce20e3c3e974b7a44ce4/crates/adlc/src/dashboard/web.rs#L572-L578) and [L637-L648](https://github.com/mentimeter/adlc-next/blob/63a4224b09dba1854400ce20e3c3e974b7a44ce4/crates/adlc/src/dashboard/web.rs#L637-L648): title and `sessions`, read only.
- [`crates/adlc-conformance/src/core.rs`](https://github.com/mentimeter/adlc-next/blob/63a4224b09dba1854400ce20e3c3e974b7a44ce4/crates/adlc-conformance/src/core.rs#L109-L127): test isolation list, changed.
- [`apps/openchamber/service/main.ts`](https://github.com/mentimeter/adlc-next/blob/63a4224b09dba1854400ce20e3c3e974b7a44ce4/apps/openchamber/service/main.ts#L653-L655) and [L693-L696](https://github.com/mentimeter/adlc-next/blob/63a4224b09dba1854400ce20e3c3e974b7a44ce4/apps/openchamber/service/main.ts#L693-L696): Work Status and chat lookup, changed.
- [`apps/openchamber/src/shared/app.ts`](https://github.com/mentimeter/adlc-next/blob/63a4224b09dba1854400ce20e3c3e974b7a44ce4/apps/openchamber/src/shared/app.ts#L1011-L1018): card model call, changed.
- [`apps/openchamber/src/shared/model.ts`](https://github.com/mentimeter/adlc-next/blob/63a4224b09dba1854400ce20e3c3e974b7a44ce4/apps/openchamber/src/shared/model.ts#L85-L87) and [L123-L132](https://github.com/mentimeter/adlc-next/blob/63a4224b09dba1854400ce20e3c3e974b7a44ce4/apps/openchamber/src/shared/model.ts#L123-L132): card title and card chat, changed.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/63a4224b09dba1854400ce20e3c3e974b7a44ce4/docs/contract.md?plain=1#L22661-L22661), [L13834](https://github.com/mentimeter/adlc-next/blob/63a4224b09dba1854400ce20e3c3e974b7a44ce4/docs/contract.md?plain=1#L13834-L13834), [L14383-L14384](https://github.com/mentimeter/adlc-next/blob/63a4224b09dba1854400ce20e3c3e974b7a44ce4/docs/contract.md?plain=1#L14383-L14384) and [L14442-L14443](https://github.com/mentimeter/adlc-next/blob/63a4224b09dba1854400ce20e3c3e974b7a44ce4/docs/contract.md?plain=1#L14442-L14443): session default, `sessions`, `session.open` and watched sessions, changed.

### Changes

- Port the build of branch `fix/run-keeps-its-chat` onto this base. Do not copy its `.adlc/changes/t-6edvtq` folder.
- `cli.rs`: with no `--session` and no Claude Code session, use `OPENCODE_SESSION_ID` when it is set and not blank. `explicit_session` stays false. Check 1.
- `verbs.rs` and contract §8: the session defaults to `OPENCODE_SESSION_ID` under OpenCode, else `cli`. No check: docs.
- `core.rs`: add `OPENCODE_SESSION_ID` to the variables that isolated test commands clear, so a test run inside OpenCode keeps the `cli` default. No check: test isolation only.
- `dashboard/mod.rs` `row()`: when the end of the holder chain is `cli`, set the open session to `root_session`, else `start_session`, when that is a plain id other than `cli`. Always add `root_session` to `watch`, so it shows in `sessions`. Contract text at L13834, L14383 and L14442 follows. Check 2.
- `service/main.ts`: a small `preferredRun` helper lets `statusView` and `runForSession` prefer an open run over a finished one. The sidebar mark part of the earlier build is gone, because main removed `updateMarks`. Check 3.
- `model.ts`/`app.ts`: `runTitle` and `runModel` take the board's runs. A finished run whose open chat is in an open run's chats takes its title from `request`. Check 4.
- `model.ts` `chatSessionOf`: when `session.open` is `cli`, use the first plain id from `sessions`. Check 5.
- Rebuild the three OpenChamber bundles with `bun run build` in `apps/openchamber`; do not merge them by hand. No check: generated files.

### Implementation choices

- The fallback keeps `cli` when neither root nor start session is a plain id.
- Keep the extension rules as small pure helpers so table rows can test them.

### Test plan

- Test: `crates/adlc-next/tests/cli/cli.rs` (rows named with `opencode_session`).
- Test: `crates/adlc-next/tests/dashboard/dashboard.rs` and `crates/adlc-next/tests/dashboard/dashboard_web.rs` (rows named with `root_session`).
- Test: `apps/openchamber/test/service.test.ts` and `apps/openchamber/test/model.test.ts` (tests named with `shared chat` or `root chat`).
- Unchanged: it calls `live::open_session` on a built row, not how the snapshot picks the open chat.
  - `crates/adlc-next/tests/dashboard/dashboard_live.rs`
- Unchanged: they check how the engine sets `root_session`, which this plan does not change.
  - `crates/adlc-next/tests/lifecycle/lifecycle.rs`
  - `crates/adlc-next/tests/owner/human_gates.rs`
  - `crates/adlc-next/tests/owner/owner_confirmation.rs`
  - `crates/adlc-next/tests/planning/owner_wait_vectors.rs`
  - `crates/adlc-next/tests/planning/related_handoff.rs`
  - `crates/adlc-next/tests/signals/signals_harness_judge.rs`
- CI tools: `cargo fmt`, `cargo clippy -- -D warnings`, `bun run typecheck` in `apps/openchamber`.

### Checks

Check 1: `cargo nextest run -p adlc-next --test cli opencode_session`
Check 2: `cargo nextest run -p adlc-next --test dashboard root_session`
Check 3: `bun --cwd apps/openchamber test test/service.test.ts -t "shared chat"`
Check 4: `bun --cwd apps/openchamber test test/model.test.ts -t "shared chat"`
Check 5: `bun --cwd apps/openchamber test test/model.test.ts -t "root chat"`
