# Stop the pull request feedback wait 15 minutes after the last commit

## Intent

After a run opens its pull request, the chat waits for pull request feedback and checks every 30 seconds until the pull request is merged or closed. That is too aggressive. The wait should listen for 15 minutes after the last commit, then stop. That is enough to catch and act on automated comments, such as a security scanner bot.

## Done when

1. The feedback wait listens for 15 minutes after the last commit, then stops: with no new comment, review, failing check or conflict in that time, it ends without waking the chat.
2. A new commit on the pull request starts a new 15-minute window.
3. Inside the 15 minutes, new feedback still wakes the chat, as it does today.
4. A merged or closed pull request still ends the wait at once.
5. The wait stops at the 15-minute mark even when checks still run. A check that fails later does not wake the chat.

## Behavior choices

- The 15 minutes count from the first time the wait sees the pull request's current head commit. The chat starts the wait right after it pushes, so this is the time of the last commit, within one 30-second check.
- A wake ends the wait, as today. The chat starts a new wait after it acts, and that wait gets its own 15 minutes.
- The 15 minutes also apply while no pull request record exists yet.

## Out of scope

- The 30-second check interval.
- The child run wait.
- The wording of the line that tells the chat to start the wait.
- Issue #3143, about listeners that started before the run.

## Changed tests

- `apps/openchamber/test/service.test.ts`: the wait-only-for-work table gets rows for the 15-minute end and for a new commit.

---

## Appendix

### Links

- [`apps/openchamber/service/main.ts`](https://github.com/mentimeter/adlc-next/blob/2c3dcd2e2c9a43cbfd21244ff2f591ea2872da2d/apps/openchamber/service/main.ts#L828-L880): `waitStart` and `checkPrFeedback`. Changes.
- [`apps/openchamber/package.json`](https://github.com/mentimeter/adlc-next/blob/2c3dcd2e2c9a43cbfd21244ff2f591ea2872da2d/apps/openchamber/package.json#L161-L174): the `pr-feedback` wait description says it ends only on merge or close. Changes.
- [`apps/openchamber/README.md`](https://github.com/mentimeter/adlc-next/blob/2c3dcd2e2c9a43cbfd21244ff2f591ea2872da2d/apps/openchamber/README.md?plain=1#L75-L79): describes the waits. Changes.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/2c3dcd2e2c9a43cbfd21244ff2f591ea2872da2d/docs/contract.md?plain=1#L19068-L19070): the `adlc/pr-feedback` wait rule. Changes.
- [`apps/openchamber/test/service.test.ts`](https://github.com/mentimeter/adlc-next/blob/2c3dcd2e2c9a43cbfd21244ff2f591ea2872da2d/apps/openchamber/test/service.test.ts#L555-L638): the `waitOnlyForWork` table. Changes.
- [`crates/adlc/src/feedback.rs`](https://github.com/mentimeter/adlc-next/blob/2c3dcd2e2c9a43cbfd21244ff2f591ea2872da2d/crates/adlc/src/feedback.rs#L423-L434): the feedback reply already carries `pullRequest.headSha`. Unchanged.

### Changes

- `apps/openchamber/service/main.ts`: add `PR_FEEDBACK_WINDOW_MS = 15 * 60 * 1000`. Add `head` (the reply's `pullRequest.headSha`, or `null`) and `since` (epoch ms) to the `pr-feedback` wait state in `waitStart` and every state that `checkPrFeedback` returns. In `checkPrFeedback`, keep the merged-or-closed check first and the fresh-item or new-conflict wake second. Then, when `head` differs from the stored head, or the state has no numeric `since`, set `since` to now. When now minus `since` is at least the window, return `{ id, complete: true }`, also when checks are still pending. Apply the same window on the no-reply path. Check 1, Check 2, Check 3, Check 4, Check 5.
- `apps/openchamber/package.json`: the wait description says it ends 15 minutes after the last commit, or when the pull request is merged or closed. No check: manifest text.
- `apps/openchamber/README.md` and `docs/contract.md`: describe the 15-minute end, the reset on a new commit, and that pending checks do not extend it. No check: docs.

### Implementation choices

- Tests pass a wait state with `since` set sixteen minutes in the past. No test sleeps.
- The extra state fields stay far below OpenChamber's 4,096-character state limit.

### Test plan

Test: `apps/openchamber/test/service.test.ts`. Extend the `waitOnlyForWork` table with an optional state change for the check, and add these rows:

- `a quiet pull request ends 15 minutes after the last commit`: state `since` sixteen minutes ago, same head, nothing new; expect `complete: true`.
- `a new commit restarts the 15 minutes`: state `since` sixteen minutes ago, head `aaa`, reply head `bbb`, nothing new; expect `fired: false` and a recent `since`.
- `pending checks do not extend the 15 minutes`: state `since` sixteen minutes ago, same head, checks still pending, nothing new; expect `complete: true`.
- `fresh feedback after 15 minutes still wakes`: state `since` sixteen minutes ago, one new item; expect a wake.

- Unchanged: `.github/scripts/exhaustive-watch.test.ts`: it tests a CI script that reads its own `headSha`, not the wait.

CI runs `bun test apps/openchamber/test` for `apps/openchamber/**`.

### Checks

Check 1: `bun test apps/openchamber/test/service.test.ts -t "a quiet pull request ends 15 minutes after the last commit"`
Check 2: `bun test apps/openchamber/test/service.test.ts -t "a new commit restarts the 15 minutes"`
Check 3: `bun test apps/openchamber/test/service.test.ts -t "settled checks with a failing check wake"`
Check 4: `bun test apps/openchamber/test/service.test.ts -t "pull request ends the wait"`
Check 5: `bun test apps/openchamber/test/service.test.ts -t "pending checks do not extend the 15 minutes"`
