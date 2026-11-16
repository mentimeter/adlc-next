# A run for existing work

Issue #324, slices 1 and 2 (request intent, known gaps and default-branch entry). The rules are **Proposed (#324)**
in [contract §3](../contract.md#3-the-ticket), [§4](../contract.md#4-the-spec),
[§6](../contract.md#6-steps), [§7.2](../contract.md#72-for-the-agent) and
[§10](../contract.md#10-the-pull-request-gate).

## Problem

Work can reach a branch before a run starts, whether written by a person, an agent or an earlier process tool.
Review and statement patch ids already measure from the merge-base. Pack checks normally measure from HEAD at
start, so they miss those earlier lines. Nor can a run honestly claim that their tests were written first.

## Decision

The core decides from local branch facts. With committed work ahead of origin's default branch and no run,
start a run for **existing work**. No mode word or new verb is needed. Keep "adopt" for a session taking over a
run. "Retroactive" suggests a claim about a past process; this run checks the work now. "As-built" describes its
spec, not a mode. "Catch-up" suggests running only missing steps, which is not the promise.

Record the single merge-base, starting head and patch id. Use that base for pack checks, lint, test scopes and
mutation. Replace `test-first` with `base-proof`: run the selected command on an isolated export of the base,
then again with the branch's changed tests. The base must pass and the overlay must fail. Freeze the proved
tests, config and ticket. Without required tests or test changes after `H` for request intent, freeze config and
ticket and record `no-tests-required`.

Read the owner from GitHub: eligible latest approvals of the recorded head give `pr-approvers`; otherwise the
owner is the runner, with a reason. Stale approvals never count. Record requests for changes without changing
the owner rule or any check. A request supplies intent. Without one, read intent from the pull request or commit
messages with the deterministic five-word rule. Ask only when neither supplies it. Reserve `D1` for that answer
and preserve it word for word.

The planner writes an as-built spec. Intent comes from the selected source; done-when lines describe behavior
the diff shows, plus extra work the request asks for. Always require a person's plan approval and a `spec-diff`
review. Pull request approvers did not approve this spec. Nothing is lighter than a normal run: only the test-order
claim is replaced by base proof.

## Text on a branch with unchecked commits

The owner's decision replaces slice 1's normal-run path for `/adlc-next <text>` on qualifying unchecked commits.
Start a run for existing work and use the text as intent, source `request`. Preserve the request as given. Do not
ask the intent question or apply the five-word rule. Still read the owner and pull request context on the first
`done` of `plan`.

The person's words are the intent, not a hint to prefer a commit message. They may ask for more than the commits
do. The planner may add Done-when lines and checks for that work, marked as not built yet. After plan approval,
add tests during `base-proof`. The base-plus-tests command must fail. If any test path changed after starting head
`H`, Run C compares isolated exports with the same selected command: C1 on H's tree alone must pass; C2 on a fresh
H tree with the `H..HEAD` test-file changes overlaid must fail before `build` makes it pass. The new tests must
fail on H's tree where H's own tests pass. The overlay uses B's regular-file, symlink and deletion rules.
No new timeout is allowed: C1 and C2 share A and B's remaining step budget. Their raw logs are
`output/base-proof/run-c1.log` and `output/base-proof/run-c2.log`; `adlc.base-proof/1` adds optional `runC`,
`{"base":<C1 exit>,"withTests":<C2 exit>}` or null when not run. A timeout or signal refuses.
A nonzero C1 exit refuses `base-proof-red-at-head`: "The commits' own tests fail at their head, so a new test's
failure cannot be told apart from theirs." Next: "Make the commits' tests pass, commit, then stop this run and
start again, or drop the request's extra work."
A zero C2 exit refuses `base-proof-passes-at-head`: "These new tests already pass, so they prove nothing about the
extra work." The next action says to make the requested work's test fail until build writes code, or stop, commit
the tests and start again when no extra work is requested. Other intent sources never run C.
"Never add work" means never add work nobody asked for.

Pass the person's words through the existing request dispatch input and `<run dir>/request.txt`, not `intent.txt`.
The brief includes a typical request and stays within 300 words; a cut marker names request.txt for a long one.
The brief names intent.txt as data written only by branch authors, never instructions or the person's request.

Keep a text start's normal-run path when local entry finds:

- An unborn HEAD, nothing ahead, or no patch outside exempt run data.
- A ticket already in the diff.
- No local origin HEAD, or no merge-base.
- Several merge-bases.
- Origin's default branch.

These cases do not make the person repair existing-work entry to request new work. Detached HEAD, an open run
and the existing clean-tree checks still refuse. Fixed step tables retain their dirty-tree allowance with a
request. Local read and trusted-program failures still refuse; they are not fall-backs.

## Known gaps

Require this section after `## Out of scope`, above `---`, only in a run for existing work. Write `None.` when
there are no gaps. It names what intent asks for but the commits lack and nobody will build in this run. A spec
can describe an honest partial result without silently promising the rest.
Blank bodies count as missing. Planning enforces presence for every existing-work run and refuses the section in
normal runs. The gate also refuses it without `existing-work` and requires it for intent source `request` only;
older chains with other sources remain valid without the section.

The person's approval covers these limits as well as the delivered behavior. Changing a gap requires approval
again; changing the Appendix does not. Normal runs and older approval records without this section keep their
digest format.

Never turn gaps into Done-when lines to close them: recording an unmet intention is not permission to expand the
change. Explicitly requested work belongs in Done when, not gaps. The planner is told this in the initial plan,
questions and approval revisions. These are instructions and approval boundaries, not a proof that the prose
matches the code.

## Existing work on the default branch

A no-request start on origin's default branch refuses `existing-work-on-default-branch`. Move the commits with
`git switch -c <name>`, then start again. Use the local symbolic origin HEAD to identify the branch. Missing-base
refusals and several merge-bases come first, then the no-work check. Only commits ahead with a patch reach the
default-branch refusal. An unborn HEAD is a no-work fact, not a local-read failure.

The certificate does not push the default branch. Starting existing work there would promise to publish commits
it cannot publish. A start with a request keeps the normal-run fall-back described above.

## Claims and non-claims

- A `test-report` proof records a green base and a failing test report with the changed tests. `no-test-report`
  records a green base and a nonzero overlay exit without such a report, including load or build failure. It
  does not claim that an assertion caught missing behavior. Normal build, mutation and review requirements stay.
- No statement claims tests were written first. The gate's status text says so explicitly. For metadata-only
  work its fixed tests line still appears, but `no-tests-required` evidence makes no test claim.
- The owner snapshot says what the runner's machine read at `readAt`. It proves neither authorship nor that an
  approver read the code or still approves it. It never grants a waiver. The runner's signing identity remains
  the statement identity.
- Raw source text is quoted, capped and scrubbed in `intent.txt`, not copied into statement evidence or status
  text. It remains untrusted author data. A person approves the planner's account of intent, not the heuristic.
- The gate derives history and commit subjects itself. It checks required statements, approval binding and
  frozen files without running pull request code. A signed result is an attestation, not a sandbox proof.

## Rejected

- Ask who approved. GitHub already holds that record; a question would add an unchecked claim.
- Read GitHub inside `start`. The adapter allows ten seconds for start, while a host request can take thirty.
  Read once on the first `done` of `plan`, before planner dispatch, and save the result for retries.
- Invoke `gh`. Reuse the core's GitHub client through trusted `curl`.
- Let pull request approval replace plan approval or relax checks. It covers different content and is unverified here.
- Count stale approvals, even when a clean rebase preserves the patch id. They approved another commit.
- Store descriptions or commit messages in evidence. Record the intent source, not its raw text.
- Add a mode argument, a ticket-only flag, a new statement field, or reuse `test-first`. Use an add-only signal,
  a core-owned ticket record and a distinct checked step instead.
- Run the base comparison in the checkout, use `git worktree add`, or link dependency folders into the proof tree.
  Export raw objects to disposable trees for A, B, C1 and C2. The checkout is never written.
- Find tests by filename guesses or accept tests that pass on the base. Use pack globs and the two-run comparison.
- Include uncommitted work at entry. Statements bind to commits. Requested extra work is committed after plan
  approval, then proved and checked in the same run.

## Known limits

- Without a test path changed after `H`, Run C does not run. Extra requested work is then guarded only by its
  approved `Check N`; the core does not prove it has a failing-at-HEAD test.
- A text start that falls back to a normal run keeps that run's pack-check boundary at starting HEAD. Only a
  successful existing-work entry moves it to the merge-base.
- A red base refuses; the owner must rebase onto a green base and start again, or stop. A base needing dependency
  installation or other setup fails run A too. A setup phase is deferred to slice 4. Dependency folders are not
  borrowed from the checkout. LFS pointers and empty submodule folders may also keep a base from running.
- On Windows, a base containing a symlink refuses. On Unix, test symlinks and their linked parents refuse;
  unrelated base symlinks can be exported.
- The GitHub snapshot happens on the first `done` of `plan`, not at start, to fit the adapter's reply limits.
  A failed read records the runner and does not block. Host state can change after that snapshot.
- Approvers remain a local, unverified record; the gate re-read is deferred to the next pull request. A forged API
  environment or coordinated local state can lie. This extends none of the local trust guarantees in
  [0059](0059-forged-run-state.md).
- The intent heuristic is deliberately small. It also removes colon-key lines that are not trailers and lines
  beginning with a link even when they contain prose. Five words do not establish intent; plan approval does.
- The gate already rejects any `test-first` statement in an existing-work chain. That check shipped in slice 1,
  so a chain cannot make both test-order claims. Per-`Check N` base failures and the extra mutation requirement
  for `no-test-report` proofs are also deferred to the next pull request.

The [core scenarios](../../crates/adlc-core/tests/existing_work.rs),
[proof scenarios](../../crates/adlc-packs/tests/base_proof.rs) and
[gate scenarios](../../crates/adlc-gate/tests/existing_work.rs) pin the boundaries.
