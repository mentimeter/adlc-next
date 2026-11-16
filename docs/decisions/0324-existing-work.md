# A run for existing work

Issue #324, slice 1. The rules are **Proposed (#324)** in [contract §3](../contract.md#3-the-ticket),
[§6](../contract.md#6-steps), [§7.2](../contract.md#72-for-the-agent) and
[§10](../contract.md#10-the-pull-request-gate).

## Problem

Work can reach a branch before a run starts, whether written by a person, an agent or an earlier process tool.
Review and statement patch ids already measure from the merge-base. Pack checks normally measure from HEAD at
start, so they miss those earlier lines. Nor can a run honestly claim that their tests were written first.

## Decision

The core decides from local branch facts. With no request and committed work ahead of origin's default branch,
start a run for **existing work**. No mode word or new verb is needed. Keep "adopt" for a session taking over a
run. "Retroactive" suggests a claim about a past process; this run checks the work now. "As-built" describes its
spec, not a mode. "Catch-up" suggests running only missing steps, which is not the promise.

Record the single merge-base, starting head and patch id. Use that base for pack checks, lint, test scopes and
mutation. Replace `test-first` with `base-proof`: run the selected command on an isolated export of the base,
then again with the branch's changed tests. The base must pass and the overlay must fail. Freeze the proved
tests, config and ticket. Without required tests, freeze config and ticket and record `no-tests-required`.

Read the owner from GitHub: eligible latest approvals of the recorded head give `pr-approvers`; otherwise the
owner is the runner, with a reason. Stale approvals never count. Record requests for changes without changing
the owner rule or any check. Read intent from the pull request or commit messages with the deterministic
five-word rule. Ask only when neither supplies it. Reserve `D1` for that answer and preserve it word for word.

The planner writes an as-built spec. Intent comes from the selected source; done-when lines describe behavior
the diff shows. Always require a person's plan approval and a `spec-diff` review. Pull request approvers did not
approve this spec. Nothing is lighter than a normal run: only the test-order claim is replaced by base proof.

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
- Prove in the checkout, use `git worktree add`, or link dependency folders into the proof tree. Export raw
  objects to a disposable tree that shares no clone config or working files.
- Find tests by filename guesses or accept tests that pass on the base. Use pack globs and the two-run comparison.
- Include uncommitted work, or combine this entry path with a request for new work. Statements bind to commits;
  this slice checks the recorded existing change.

## Known limits

- Normal runs on a branch with unchecked commits retain the same pack-check boundary hole. Changing that entry
  path is follow-up work, outside this slice.
- A red base refuses; the owner must rebase onto a green base and start again, or stop. A base needing dependency
  installation or other setup fails run A too. A setup phase is deferred to slice 4. Dependency folders are not
  borrowed from the checkout. LFS pointers and empty submodule folders may also keep a base from running.
- On Windows, a base containing a symlink refuses. On Unix, test symlinks and their linked parents refuse;
  unrelated base symlinks can be exported.
- The GitHub snapshot happens on the first `done` of `plan`, not at start, to fit the adapter's reply limits.
  A failed read records the runner and does not block. Host state can change after that snapshot.
- Approvers remain a local, unverified record until slice 2. A forged API environment or coordinated local state
  can lie. This extends none of the local trust guarantees in [0059](0059-forged-run-state.md).
- The intent heuristic is deliberately small. It also removes colon-key lines that are not trailers and lines
  beginning with a link even when they contain prose. Five words do not establish intent; plan approval does.
- The gate already rejects any `test-first` statement in an existing-work chain. That check shipped here rather
  than waiting for slice 2, so a chain cannot make both test-order claims.

The [core scenarios](../../crates/adlc-core/tests/existing_work.rs),
[proof scenarios](../../crates/adlc-packs/tests/base_proof.rs) and
[gate scenarios](../../crates/adlc-gate/tests/existing_work.rs) pin the boundaries.
