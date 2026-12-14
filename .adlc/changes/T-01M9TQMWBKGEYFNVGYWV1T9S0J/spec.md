# Name the stalled request in OpenCode timeouts and keep quick checks off a long done

## Intent

Make OpenCode plugin timeouts say which request stalled, and stop a long `done` from holding up quick tool checks and status calls ([issue #1732](https://github.com/mentimeter/adlc-next/issues/1732)).

- Today a timeout does not say which request stalled or how long it waited.
- All requests share one `serve` process, which answers one request at a time.
- A subagent's `done` can run tests for minutes. Tool checks from the main session wait behind it.
- When they wait too long, the plugin stops the core, and tools run unguarded until it restarts.

Only the OpenCode plugin changes. The core's `serve` verb stays as it is.

## Done when

1. When the plugin stops a silent core, the message names the stalled request, how long it waited, and how many other requests were waiting.
2. When a request misses its limit and the core keeps running, the message names the same three facts.
3. While a `done` that announced a long limit runs, a tool check and a status call from another session answer within their normal 10-second limit.
4. While no request with a long limit runs, the plugin keeps one `serve` process, and replies keep their order.

## Behavior choices

- Each timeout message keeps its current opening words. The details follow as a new last sentence, so existing readers and tests still match.
- The plugin starts a second serve process only while the first one runs a request that announced a long limit. It starts it when a tool check or status call arrives at that time.
- Tool checks, status calls and the guard's quick undo check go to the second process at that time. All other requests stay on the first process, in order.
- Usage reports and turn ends stay on the first serve process, in the order the plugin sends them. The core makes them wait for a running `done` anyway, so moving them would block tool checks instead.
- Once started, the second process stays until the plugin closes. It fails, restarts and warns by the same rules as the first.
- The plugin README describes the second process and the new message details.

## Out of scope

- Any change to the core, including the `serve` verb and its `waitsFor` line.
- Showing what a waiting `done` waits for in the session title or a notice.
- The false turn-end reminder after a core restart, and the cancelled subagent result from the issue's evidence.
- Changes outside `adapters/opencode/`, including `docs/contract.md`. The change stays inside adapters/opencode/ and updates only the plugin README among the docs.

## Changed tests

- `adapters/opencode/test/failure-cause.test.mjs`: gains new cases for the message details. Its existing cases keep their assertions.
- `adapters/opencode/test/phased-budget.test.mjs`: gains a case for a quick call during a long `done`. Its existing cases keep their assertions.

---

## Appendix

### Links

- `https://github.com/mentimeter/adlc-next/commit/ac860781c6e2dc730933e757076cdd8fdf797df6`: read with `git show`; the plugin and `serve.rs` match the current tree in the parts this plan touches.
- `https://github.com/mentimeter/adlc-next/blob/ac860781c6e2dc730933e757076cdd8fdf797df6/adapters/opencode/undo.mjs#L20`: read; `DEAD` is a fixed string.
- `https://github.com/mentimeter/adlc-next/blob/ac860781c6e2dc730933e757076cdd8fdf797df6/crates/adlc-core/src/serve.rs#L68-L152`: read; `serve_watched` handles one line at a time.
- `https://github.com/mentimeter/adlc-next/blob/ac860781c6e2dc730933e757076cdd8fdf797df6/adapters/opencode/undo.mjs#L119-L231`: read; `coreConnection` holds one process and times only the oldest pending request.
- `https://github.com/mentimeter/adlc-next/blob/ac860781c6e2dc730933e757076cdd8fdf797df6/crates/adlc-core/src/serve.rs#L93`: out of scope; the `waitsFor` frame is left to the parallel lock change.
- `https://github.com/mentimeter/adlc-next/blob/ac860781c6e2dc730933e757076cdd8fdf797df6/adapters/opencode/undo.mjs#L187-L196`: read; `c.arm` ignores `waitsFor`, and this plan keeps that.

### Changes

- `adapters/opencode/undo.mjs`:
  - Store `sent: Date.now()` on each pending entry in `ask`.
  - A `detail(p, pending)` helper builds the last sentence: the op, the seconds since `p.sent` with one decimal, and `pending.size - 1` other requests. Example: `The done request waited 70.0 s; 2 other requests were waiting.`
  - `missed(op)` becomes `missed(p, pending)` and appends `detail`. The timer in `c.arm` passes them. `stop(DEAD)` from the stall timers appends `detail` for the `late` entry.
  - `coreConnection` becomes a factory for one lane. `plugin` builds `main` (spawned at load, as today) and `quick` (spawned on first use). A small router exposes `connection(op, args)` and `ask(...)`.
  - Routing: `tool-before`, `status`, and `session-reverted` with `event: false` go to `quick` when `main`'s oldest pending entry has `budgetPhase > 0`, or when `quick` already has pending requests. Everything else goes to `main`.
  - `guard` asks the router for the lane, so the outage rule reads the failure of the lane that served the call.
  - Only `main` clears `wakes` on a stop, because only `main` carries `turn-ended`. `notices` stays shared. `close` stops both lanes.
- `adapters/opencode/README.md`: "When the core is not available" names the second process and the message details.

### Implementation choices

- An on-demand second lane keeps one process and today's reply order in every flow without a long `done`. So the late-start, late-answer and spawn-count tests keep passing.
- `budgetPhase > 0` marks a request that sent a work frame. A late request without a frame keeps today's queueing, so the slow-check test keeps its single core.
- The core's `session-reverted` with `event: false` takes no run lock. Its event form can take one, so it stays on `main`.
- The core's `usage` and OpenCode's `turn-ended` take the run lock that `done` holds. Keeping them on `main` also keeps a dispatch's `usage` ahead of the next turn end.
- `drive.mjs` tracks `coreReady` and `slowDone` from the latest spawn. The quick lane spawns after `slow-done`, so `opencode_queued_write_and_turn_get_deadlines_after_slow_done` sees the same first four timers.

### Test plan

Test: `adapters/opencode/test/failure-cause.test.mjs`
- `a stopped core names the stalled request, its wait and the queue`: mode `silent-done`; the message matches `/done request waited \d+\.\d s; \d+ other requests? (was|were) waiting/` and keeps the timeout cause only.
- `a missed limit names the request, its wait and the queue`: mode `silent-start`; same detail for `start`, and the existing "missed the start time limit" text.

Test: `adapters/opencode/test/phased-budget.test.mjs`
- `a long done does not hold up tool checks or status`: mode `slow-done` (work frame of 600000 ms, then 4 s of work). Start `done`, then call `write` and `status` from another session. Both answer before `done` and within 2 s. Exactly two `serve` spawns.

Unchanged: `crates/adlc-core/tests/it/opencode_adapter.rs`: its late-start, late-answer, slow-check and `broken_core` cases have no work frame, so they keep one process; the slow-done case keeps its first four timers.
Unchanged: `adapters/opencode/test/undo.test.mjs`, `adapters/opencode/test/undo-integration.test.mjs`, `adapters/opencode/test/usage.test.mjs`: undo events and usage stay on the first process.
Unchanged: `crates/adlc-core/tests/it/adapter_ops.rs`, `crates/adlc-core/tests/it/build_steps.rs`: they test the core's `session-reverted` op and `waitsFor` reply, which this plan reads without changing.

CI installs node and cargo. Filters reject `--`.

### Checks

Check 1: `node --test --test-name-pattern="a stopped core names the stalled request" adapters/opencode/test/failure-cause.test.mjs`
Check 2: `node --test --test-name-pattern="a missed limit names the request" adapters/opencode/test/failure-cause.test.mjs`
Check 3: `node --test --test-name-pattern="a long done does not hold up" adapters/opencode/test/phased-budget.test.mjs`
Check 4: `cargo test --offline -p adlc-core --test it opencode_late_answer_reports_an_unknown_outcome`
