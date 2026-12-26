# Hold the pull request as a draft only for a real reason, and say why

## Intent

A run in its own worktree got a false draft hold: the turn-end reminder read the main checkout and could not compare the Appendix checks. The owner was not told why the pull request stayed a draft. This change fixes [#2873](https://github.com/mentimeter/adlc-next/issues/2873), [#2874](https://github.com/mentimeter/adlc-next/issues/2874) and [#2875](https://github.com/mentimeter/adlc-next/issues/2875) in one pull request.

## Done when

1. A run in a separate worktree, whose Appendix checks did not change after approval, gets the same draft decision from a turn end in the main checkout as from `next` in its worktree. Neither says that the core could not compare the checks.
2. When the core cannot compare the Appendix checks, the pull request instruction gives the reason and the next action. It never also says that the checks changed after the plan approval.
3. When the core cannot compare the Appendix checks, the "ADLC: needs your decision" section of the saved description gives the reason, not a "Changed check" line.
4. A finished run that holds the pull request as a draft names the hold, its reason and the owner's next action in the finished message. A run without a hold keeps today's message.

## Behavior choices

- The run's checkout is the worktree that has the run's branch checked out. When no worktree has it, the core uses the checkout that it runs in, as today.
- A run whose checks the core cannot compare still holds the pull request as a draft. Only the words change.
- An eval run keeps its finished message.

## Out of scope

- Approval and finish messages of issues #2877 and #2878, and progress updates of #2876 and #2879. Other pull requests hold them.
- Other turn-end reminders that do not read the run's files.

## Changed tests

- `crates/adlc-core/src/pull_request_step.rs`: the instruction table gets a row for a check that the core could not compare.
- `crates/adlc-core/src/pull_request_step/follow_ups.rs`: the section test gets a row for a check that the core could not compare.
- `crates/adlc-next/tests/build/pull_request_step.rs`: two new tests, for the turn end from the main checkout and for the finished message.

---

## Appendix

### Links

- `https://github.com/mentimeter/adlc-next/issues/2873`: read. The false hold from the wrong checkout.
- `https://github.com/mentimeter/adlc-next/issues/2874`: read. The compare-failed reason is dropped, and the text contradicts itself.
- `https://github.com/mentimeter/adlc-next/issues/2875`: read. The finished message does not name the draft hold.

### Changes

- [`crates/adlc-core/src/engine/adapter.rs`](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/crates/adlc-core/src/engine/adapter.rs#L2426-L2469): `turn_ended` discovers the repository from `self.cwd` ([L1408-L1413](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/crates/adlc-core/src/engine/adapter.rs#L1408-L1413)). At `pull-request` it passes that `repo.top` to `evidence_records`, `held_checks_in`, `has_continued_failed_step` and `tail`. `checks_since_approval` then reads `spec.md` from the main checkout's working tree, fails, and gives `compare-failed`. Resolve the run's checkout from `st.branch` with `git worktree list` and pass its top to every one of these calls. Check 1.
- New shared helper, for example in [`crates/adlc-core/src/git.rs`](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/crates/adlc-core/src/git.rs#L110-L127): the checkout top of a run's branch, else the given top. It reuses the parsing of `checkout_of` in [`run_record.rs`](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/crates/adlc-core/src/run_record.rs#L907-L922). Check 1.
- [`crates/adlc-core/src/engine/packet.rs`](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/crates/adlc-core/src/engine/packet.rs#L218-L226) and [`crates/adlc-core/src/reopen.rs`](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/crates/adlc-core/src/reopen.rs#L822-L825): use the same helper, so the packet, the reminder and `reopen` read the same tree. Check 1.
- [`crates/adlc-core/src/pull_request_step.rs`](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/crates/adlc-core/src/pull_request_step.rs#L199-L244): for a `compare-failed` check, `decisions_text` and `decision_sentence` carry the check's line with its reason and a next action (call `next`, or restore the named state). Check 2.
- [`crates/adlc-core/src/pull_request_step/follow_ups.rs`](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/crates/adlc-core/src/pull_request_step/follow_ups.rs#L706-L730): `instruction` says "changed after the plan approval" only when a held check is not `compare-failed`. [`sections`](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/crates/adlc-core/src/pull_request_step/follow_ups.rs#L571-L590) labels a `compare-failed` line as the compare failure, not as a changed check, and counts it apart. Checks 2 and 3.
- [`crates/adlc-core/src/engine/packet.rs`](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/crates/adlc-core/src/engine/packet.rs#L66-L115): `finished_instruction` adds one owner line when a non-eval run with a recorded pull request leaves a draft hold. A function in `pull_request_step.rs` builds the line from `decisions_text`, with the run's checkout top. Check 4.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/docs/contract.md?plain=1#L888-L893) and [the finished message](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/docs/contract.md?plain=1#L9128-L9140): the compare-failed line gives its reason; the core reads the run's checkout; the finished message names a draft hold. No check: docs.

### Implementation choices

- Both new tests drive the engine directly, as `personal_draft_and_title_rule_change_publication_instructions` does. Neither is a full lifecycle test.
- Check 1 adds a worktree for the run's branch, keeps the approved checks, and compares the turn-end reply from the main checkout with the `next` packet from the worktree. No unit test can show a turn end from another checkout.
- Check 4 writes `pull-request.json` and a `plan-approved` log line with a `planCommit` that the repository does not hold. The finished packet names the hold. Without that line, it is today's message.

### Test plan

Test: `crates/adlc-next/tests/build/pull_request_step.rs`
Test: `crates/adlc-core/src/pull_request_step.rs`
Test: `crates/adlc-core/src/pull_request_step/follow_ups.rs`

### Checks

Check 1: `cargo nextest run -p adlc-next --test build turn_end_in_the_main_checkout_gives_the_draft_decision_of_the_worktree`
Check 2: `cargo nextest run -p adlc-core instruction_names_the_unfixed_review_findings_that_the_core_adds`
Check 3: `cargo nextest run -p adlc-core the_sections_link_the_certified_commit_and_say_where_a_line_moved`
Check 4: `cargo nextest run -p adlc-next --test build finished_message_names_the_draft_hold`
