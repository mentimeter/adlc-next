# Drop CLI commands from owner-facing text

## Intent

Owners act through the chat, and the agent runs the commands. Owner text should say what can happen, with no CLI command or agent term. Agent-only text keeps its exact routes. See [issue #2822](https://github.com/mentimeter/adlc-next/issues/2822).

## Done when

1. Every `stop` choice of a question where the run needs the owner says "The commits stay on the branch, and you can resume the run later." once. The report of a failing test outside the change says "or resume this run later" and gets no second sentence.
2. The fix for tests that failed before the change says to ask the agent to move the run. Its vector excludes `adlc-next ` and `` `confirm` kind ``.
3. The move check result and the `retry` choice say "Ask the agent to move it".
4. A build failure that the core carries on past says to ask the agent to move the run.
5. The end-of-run report ends with a plain next step and no command. It reads "Next: resume the run to give the agent new tries at step `<step>`." The owner-note check accepts this third kind of next step.
6. Base test notices name no `adlc-next doctor` command.
7. A stopped run's refusal and step instruction tell the agent to offer the resume page, and the terminal command only when the owner asks.
8. Agent-facing next steps still name the exact routes, such as `adlc-next move`.
9. The contract text in §6 and §7.2 matches the new wording.

## Out of scope

- The approval, re-pin and grant routes keep their terminal command.
- A rule against shell commands in agent blocker reports: a separate issue.
- Terminal refusals and dashboard fallback text, where the terminal is the last route.
- Agent-only text, such as the move hint for a repeat.

## Changed tests

- `crates/adlc-core/src/engine.rs`: new expected sentences.
- `crates/adlc-core/src/repeat_failure.rs`: new move sentence.
- `crates/adlc-core/src/base_tests.rs`: notice without the command.
- `crates/adlc-next/tests/lifecycle/stop.rs`: new stopped refusal text.
- `crates/adlc-next/tests/passes_gate/run_passes_gate.rs`: no move command.
- `crates/adlc-next/tests/planning/planning.rs`: new `stop` line.
- `crates/adlc-next/tests/cli/adapter_ops.rs`: new `stop` line.
- `crates/adlc-conformance/tests/it/planning.rs`: new `stop` lines.
- `conformance/vectors/run-state/handover-text.jsonl`: new move wording.
- `conformance/vectors/run-state/owner-note.jsonl`: new report next step.

---

## Appendix

### Links

- [`crates/adlc-core/src/resume.rs`](https://github.com/mentimeter/adlc-next/blob/d19d7c7a813f774122618f7ef86d6a84a8b9f926/crates/adlc-core/src/resume.rs#L29-L86): `stopped_next`, `resume_sentence`, `stop_keeps` and `name_resume_at_stop`. Changes.
- [`crates/adlc-core/src/test_report.rs`](https://github.com/mentimeter/adlc-next/blob/d19d7c7a813f774122618f7ef86d6a84a8b9f926/crates/adlc-core/src/test_report.rs#L158-L170): `recommendation_for`; also lines 362-368 (`decorate_build_handover`), 505-512 (`continued_message`), 612-616 and 665-671 (`report_text`). Changes.
- [`crates/adlc-core/src/repeat_failure.rs`](https://github.com/mentimeter/adlc-next/blob/d19d7c7a813f774122618f7ef86d6a84a8b9f926/crates/adlc-core/src/repeat_failure.rs#L248-L279): `move_sentence` and `move_choice` change; `MOVE_NEXT` stays.
- [`crates/adlc-core/src/engine.rs`](https://github.com/mentimeter/adlc-next/blob/d19d7c7a813f774122618f7ef86d6a84a8b9f926/crates/adlc-core/src/engine.rs#L2451-L2455): fix list of `test-failed-before-change`. Changes. Lines 2944-2950 hold the counted refusal's agent `next`; it stays.
- [`crates/adlc-core/src/unresolved.rs`](https://github.com/mentimeter/adlc-next/blob/d19d7c7a813f774122618f7ef86d6a84a8b9f926/crates/adlc-core/src/unresolved.rs#L70-L79): the report's command action. Changes.
- [`crates/adlc-core/src/owner_message.rs`](https://github.com/mentimeter/adlc-next/blob/d19d7c7a813f774122618f7ef86d6a84a8b9f926/crates/adlc-core/src/owner_message.rs#L45-L82): `ActionKind`, `OwnerAction`; the shape check at lines 225-240 and the chat parse at 330-358. Changes per D1.
- [`crates/adlc-core/src/base_tests.rs`](https://github.com/mentimeter/adlc-next/blob/d19d7c7a813f774122618f7ef86d6a84a8b9f926/crates/adlc-core/src/base_tests.rs#L675-L679): `start_notice`; also lines 780-795 and 803-807. Changes.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/d19d7c7a813f774122618f7ef86d6a84a8b9f926/docs/contract.md?plain=1#L5001-L5021): §6 retry, stop and move bullets; also lines 4525-4531, 5060-5062, 19327, 19369-19372, 19504-19507 and 19516-19517. Changes.
- [`conformance/vectors/run-state/handover-text.jsonl`](https://github.com/mentimeter/adlc-next/blob/d19d7c7a813f774122618f7ef86d6a84a8b9f926/conformance/vectors/run-state/handover-text.jsonl#L10-L10): `handover-text.build-failed-before-change`. Changes.
- [`conformance/vectors/run-state/owner-note.jsonl`](https://github.com/mentimeter/adlc-next/blob/d19d7c7a813f774122618f7ef86d6a84a8b9f926/conformance/vectors/run-state/owner-note.jsonl#L2-L2): `owner-note.stop-report-new`. Changes.

### Changes

- `resume.rs`: `stop_keeps` returns "The commits stay on the branch, and you can resume the run later." `name_resume_at_stop` skips a text that already holds "resume the run later" or "resume this run later", in place of "adlc-next resume". `stopped_next` and `resume_sentence` name the resume page first and the terminal command only when the owner asks for it. Check 1, Check 7.
- `test_report.rs`: the build handover `stop` line uses the `stop_keeps` sentence. `report_text`, `continued_message` and `recommendation_for` use the issue's new wording. Check 1, Check 4.
- `repeat_failure.rs`: `move_sentence` and `move_choice` use the issue's new wording. Check 3.
- `engine.rs`: the `test-failed-before-change` fix list uses the new move wording. Check 2.
- `owner_message.rs`: per D1, `ActionKind` gains a plain kind: a next-step sentence with no reply word and no command. The shape check and the chat parse accept it. Check 5.
- `unresolved.rs`: the report's action uses the plain kind with "resume the run to give the agent new tries at step `<step>`." Check 5.
- `base_tests.rs`: the four notices drop the doctor command, per the issue's table. Check 6.
- `handover-text.jsonl`: the vector includes the new move wording and excludes `adlc-next ` and `` `confirm` kind ``. Check 2.
- `owner-note.jsonl`: the report row uses the new next step. Check 5.
- `contract.md`: §6 and §7.2 state the new texts and the rule that owner text names no CLI command. The owner-note action row at line 19327 adds the plain next step; the unresolved-end rule at line 19516 drops the command action. Check 9.
- `repeat_failure.rs` `MOVE_NEXT` and the move refusal's next step stay as they are. Check 8.

### Implementation choices

- The report variant "or resume this run later" counts as naming the resumption, so `name_resume_at_stop` adds no second sentence.
- The stopped refusal keeps the terminal command after the page route, so the existing route-order tests in `owner_confirmation.rs` and `lifecycle/resume.rs` still pass.

### Test plan

No new test file: the checks are existing tests, edited as listed under Changed tests.

- Unchanged: they check only that the agent's route order is page first, then terminal.
  - `crates/adlc-next/tests/owner/owner_confirmation.rs`
  - `crates/adlc-next/tests/lifecycle/resume.rs`
- Unchanged: `crates/adlc-next/tests/owner/main.rs`: it only declares the `owner_confirmation` module.

### Checks

Check 1: `cargo nextest run -p adlc-core every_handover_stop_choice_names_the_resumption`
Check 2: `cargo nextest run -p adlc-core handover_text_vectors`
Check 3: `cargo nextest run -p adlc-core a_repeat_names_the_default_branch_commit_and_whether_a_move_is_possible`
Check 4: `cargo nextest run -p adlc-next a_build_failure_at_the_round_limit_goes_on_with_no_owner_question`
Check 5: `cargo nextest run -p adlc-core each_cause_after_planning_gets_its_rounds_then_ends_the_run`
Check 6: `cargo nextest run -p adlc-core doctor_runs_the_test_command_once_on_head_and_records_the_failed_targets`
Check 7: `cargo nextest run -p adlc-next refuses_finished_and_stopped_without_confirmation`
Check 8: `cargo nextest run -p adlc-next a_moved_run_proves_again_on_the_newer_base_and_passes_gate`
Check 9: pull-request: docs/contract.md §6 and §7.2 hold the new owner texts and the no-command rule
