# Route a plan need in a feedback round without a route question

## Intent

In a feedback round, the change can need a new plan. Today ADLC first asks the owner to choose `revise plan`, `retry` or `stop`, and then asks for a signature. The signature is the real decision. ADLC now chooses the route from its own records and asks only when no rule decides. The owner still signs each revised plan. See [issue #3109](https://github.com/mentimeter/adlc-next/issues/3109).

## Done when

1. A round whose picked item names a changed test-first test goes from the refused `build` to the planner with no owner question.
2. A report that names a picked item goes to the planner after `owner-needed`, and counts a try after `agent-fix`.
3. With no judge, or with no usable verdict, the owner gets today's question.
4. A failed Appendix check that the agent fixes does not block the next `done` of the round.
5. After the one automatic round with a need still open, ADLC starts the revision with no question.
6. A second plan need after the automatic revision asks the owner.
7. A reached run round limit or cost limit asks the owner. No case on this path gives a run that ADLC stopped.
8. Repository rules, express approval and a leader chat cannot sign a revised plan in a feedback round. Only a person signs it.
9. The approval text names each need, each changed test-first test, each picked item and each changed `Done when` check. It holds no text that the planner wrote for the prompt.
10. `Keep the plan` restores the plan files, signs nothing and opens `build` again. The pull request check passes the round without a new plan approval.
11. An agent that changes the plan files gets the question with `retry` and `stop` after its automatic round, not an ended run.
12. The change request holds the picked items, and the run log and the round file name ADLC as the source of the route.
13. The contract sections of part 8 describe the new rules, with the matching vectors.

## Behavior choices

- The route and `Keep the plan` are always on, with no setting. Owner: Always on, no setting.
- Each round gets one automatic round of tries and one automatic revision, and both count against the run's limits. Owner: One automatic retry round and one automatic revision, both counted in the run limit and the cost limit, then ask the owner.
- Plan files that the agent edited never offer `revise plan`. Owner: it gets the same bound and then asks with retry and stop; it never offers revise plan.
- After a signed revision or `Keep the plan`, the round's `build` gets new tries.
- When the run flags failed checks and goes on, a failed Appendix check in a round is flagged too, as outside a round.
- A plan need no longer opens an owner question at once. The route decides first.
- `Keep the plan` is an answer on each surface that offers `Change`, not a new command.
- The agent lists the picked items that it left for the owner when it reports the round's `build` done. The owner sees them when the round ends.

## Out of scope

- Starting the revision at the reopen for a picked item marked as a design change. That is a separate change.
- A revision after proof files that do not match the approved records. It keeps its owner-only `revise plan`.

## Changed tests

- `crates/adlc/src/stop_point.rs`: the stop decision vector test reads new lines for this path.
- `crates/adlc/src/owner_waits.rs`: the owner-wait vectors gain the new answer and the new cause.
- `crates/adlc/src/blocker_report.rs`: the blocker report vectors gain a report that names a picked item.
- `crates/adlc/src/engine.rs`: the handover text vectors and the rows of `each_cause_after_planning_gets_its_rounds_then_ends_the_run` change for the new causes. It gains table rows for a second need, edited plan files, `Keep the plan` and the source of the route.
- `crates/adlc/src/approval_request.rs`: the repeat approval rows gain the feedback round reason and its records.
- `crates/adlc/src/approve.rs`: gains rows where the rules, express approval and a leader chat refuse a round revision.
- `crates/adlc/src/reopen.rs`: gains a row for the items that the agent left.
- `crates/adlc-next/tests/passes_gate/run_passes_gate.rs`: gains the one new end-to-end test.

---

## Appendix

### Links

- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc/src/round_scope.rs`: read, at the run base. It holds the needs and reads a failed Appendix check from the run log.
- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc/src/build_steps.rs`: read, at the run base. It refuses the round's build.
- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc/src/stop_point.rs`: read, at the run base. It ends the run at a round limit.
- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc/src/decision_judge.rs`: read, at the run base. It sorts a blocker report.
- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc/src/reopen.rs`: read, at the run base. Its build instruction names the old question.
- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc/src/signals.rs`: read, at the run base. `reopen_plan_before_build` queues the approval and does not reset tries.

Files that change or matter:

- [`crates/adlc/src/round_scope.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/round_scope.rs#L18-L135): changes. Causes, needs and the two planner change requests.
- [`crates/adlc/src/round_scope.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/round_scope.rs#L500-L551): changes. `plan_needs`.
- [`crates/adlc/src/round_scope.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/round_scope.rs#L704-L735): changes. `appendix_failed_this_round` keeps a failure until the next plan approval.
- [`crates/adlc/src/build_steps.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/build_steps.rs#L1045-L1074): changes. The two refusals of the round's build.
- [`crates/adlc/src/stop_point.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/stop_point.rs#L78-L113): changes. `decide` returns `Limit` at a round limit.
- [`crates/adlc/src/decision_judge.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/decision_judge.rs#L77-L111): matters. The blocker packet and its verdicts.
- [`crates/adlc/src/engine/done.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/engine/done.rs#L1252-L1320): changes. A report after a refusal that offers `revise plan` skips the judge today.
- [`crates/adlc/src/engine.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/engine.rs#L4238-L4264): changes. `revise_after_reconcile` starts the revision after the owner's answer.
- [`crates/adlc/src/signals.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/signals.rs#L3593-L3632): changes. `reopen_plan_before_build` writes `planRevision` with only the cause.
- [`crates/adlc/src/reopen.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/reopen.rs#L125-L126): changes. `BUILD_INSTRUCTION`.
- [`crates/adlc/src/reopen.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/reopen.rs#L990-L1000): matters. The reopen's change request already holds the picked items.
- [`crates/adlc/src/approval_request.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/approval_request.rs#L551-L700): changes. The repeat approval text and its changes file.
- [`crates/adlc/src/approve.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/approve.rs#L1902-L2066): changes. Express approval.
- [`crates/adlc/src/human_gates.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/human_gates.rs#L1211-L1282): changes. `settle_policy`.
- [`crates/adlc/src/leader_answer.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/leader_answer.rs#L392-L500): changes. Leader answers on an approval.
- [`crates/adlc/src/engine/owner_ask.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/engine/owner_ask.rs#L53-L60): changes. The approval choices.
- [`crates/adlc/src/owner_waits.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/owner_waits.rs#L119-L170): changes. The owner questions after planning.
- [`crates/adlc/src/claude_mcp.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc/src/claude_mcp.rs#L50-L50): changes. The `items` field text.
- [`crates/adlc-next/src/verbs.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc-next/src/verbs.rs#L182-L196): changes. `done` gains `--items`.
- [`crates/adlc-gate/src/round_scope.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc-gate/src/round_scope.rs#L333-L370): matters. The gate compares the plan at the round's base and head, so a restored plan needs no approval.
- [`crates/adlc-gate/tests/it/gate.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc-gate/tests/it/gate.rs#L9505-L9545): matters. `feedback_round_vectors_pass` pins the gate's feedback round rules, which stay.
- [`crates/adlc-next/tests/passes_gate/run_passes_gate.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc-next/tests/passes_gate/run_passes_gate.rs#L9010-L9075): matters. The reopen revision test is the model for the new test.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/docs/contract.md?plain=1#L10871-L10900): changes. "Round scope" plan files and "Plan revision in a feedback round".
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/docs/contract.md?plain=1#L3379-L3407): changes. "`plan-approval`: human gate policy".
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/docs/contract.md?plain=1#L19543-L19564): changes. "Packet field: `approvalPrompt`".
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/docs/contract.md?plain=1#L20006-L20166): changes. The automatic retry, the unresolved end and the owner waits after planning.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/docs/contract.md?plain=1#L33150-L33152): changes. "Proof files and the inventory" keeps its owner-only `revise plan`.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/docs/contract.md?plain=1#L34826-L34828): changes. "Leader answers".

### Changes

- `crates/adlc/src/plan_route.rs` (new): one function takes the open needs, the picked items, the report's named item, the judge's verdict and the round's spent automatic tries and revisions. It returns `restore`, `retry`, `revise` or `ask`, with the row. The first matching row of the issue's route table wins. A bounds function maps the round's counts and the run's limits to `ask`, never to an end. Check 2, Check 3, Check 5.
- `conformance/vectors/run-state/plan-route.jsonl` (new): one line per route row, the fallback and each bounds row, with a `kind` field. Check 2, Check 3, Check 5.
- `crates/adlc/src/round_scope.rs`: `PlanEdited` gets its own cause, `round-plan-edited`. A failed Appendix check is a need only while the latest build of the round failed it. `plan_change_request` holds the needs, the picked items and the report as quoted data, and does not say that the owner chose. Check 4, Check 12.
- `crates/adlc/src/build_steps.rs`: the plan-file refusal names the report and no longer says that the owner starts a new run. The needs refusal applies row 2 at once, else tells the agent its two ways. Check 1, Check 11.
- `crates/adlc/src/engine/done.rs`, `crates/adlc/src/engine.rs`: at a counted refusal or a report on this path, call the route. `revise` queues the revision with no question. `retry` takes the automatic round. `ask` opens today's question. The route never reaches the unresolved end. A passing round build records the items that the agent left. Check 1, Check 6, Check 11.
- `crates/adlc/src/stop_point.rs`: a reached run round limit or cost limit on the two new causes asks the owner instead of ending. Check 7.
- `crates/adlc/src/signals.rs`: `reopen_plan_before_build` writes `planRevision` with `cause`, `needs`, `at: "build"` and `by: "core"`, and clears the build's try count. Check 12.
- `crates/adlc/src/approval_request.rs`: the reason of a round revision and its bullets come from the round record, the needs and the plan diff. Check 9.
- `crates/adlc/src/approve.rs`, `crates/adlc/src/human_gates.rs`, `crates/adlc/src/leader_answer.rs`: refuse to settle an approval whose round record holds `planRevision`. Check 8.
- `crates/adlc/src/engine/owner_ask.rs`, `crates/adlc/src/owner_waits.rs`, the approval page and the remote page: `Keep the plan` on an automatic revision that started at build. Its answer restores the plan files in a new commit, removes the queued approval and opens build. The gate already compares the plan at the round's base and head, so it needs no change. Check 10, Check 13.
- `crates/adlc/src/reopen.rs`: `BUILD_INSTRUCTION` names the two ways and the items left for the owner. The round's pull request packet names those items. No check: the left items are a behavior choice, not an outcome; a table row in `reopen.rs` covers them.
- `crates/adlc/src/claude_mcp.rs`, `crates/adlc-next/src/verbs.rs`: `items` and `--items` on `done` at a round's build. No check: the tool text and the verb table; the same `reopen.rs` row covers the field.
- `conformance/vectors/run-state/*.jsonl`: new lines in `stop-decision`, `handover-text`, `post-plan-owner-waits` and `blocker-report`. Check 7, Check 13.
- `docs/contract.md`: the sections above describe the new rules. Check 13 checks the vectors that the contract names; the text itself has no check.

### Implementation choices

- The route log event is `plan-route` with `by: "core"`, `route`, `row` and `needs`. An automatic change request records `source: "core"`.
- The round record keeps `planRoute: {retries, revisions, left}` for the bounds and the left items.
- The judge is the existing blocker judge. Its `owner-needed` maps to `revise`, and its `agent-fix` maps to `retry`.
- A repeat `done` on an unchanged checkout with an open need falls back to `revise` once.
- The end-to-end test runs check 1 through the planner, a person's approval, the round's build and the gate. Only that sequence shows that the gate reads the approval before the round's first build.

### Test plan

Test: `crates/adlc/src/plan_route/tests.rs`, `conformance/vectors/run-state/plan-route.jsonl`, `crates/adlc-next/tests/passes_gate/run_passes_gate.rs`

- `crates/adlc/src/plan_route/tests.rs` holds checks 2 to 5: the route vectors, the fallback, the bounds and the cleared Appendix need.

- Check 10 runs the gate from the `adlc` crate on the restored round, so the gate tests need no new case.
- Unchanged: proof files that do not match the approved records keep the owner's `revise plan`.
  - `crates/adlc-next/tests/signals/signals.rs`
  - `crates/adlc/src/file_reconcile.rs`
- Unchanged: a failed measurement keeps its own revision path.
  - `crates/adlc/src/measure_step.rs`
- Unchanged: the gate's feedback round rules stay.
  - `crates/adlc-gate/tests/it/gate.rs`
- Unchanged: the round's build instruction keeps the item data rule that it checks.
  - `crates/adlc-next/tests/cli/feedback.rs`
- Unchanged: they name `build_steps` only as a module or a step table, and open no feedback round.
  - `crates/adlc-next/tests/build/build_steps.rs`
  - `crates/adlc-next/tests/build/main.rs`
  - `crates/adlc-next/tests/build/test_command.rs`
  - `crates/adlc-next/tests/build/test_first_packs.rs`
  - `crates/adlc-next/tests/cli/adapter_ops.rs`
  - `crates/adlc-next/tests/lifecycle/no_checkout.rs`
  - `crates/adlc-next/tests/lifecycle/step_table_vectors.rs`
- Unchanged: they check the approval prompt and the tool outside a feedback round, and no `items` text.
  - `adapters/opencode/test/session-capabilities.test.mjs`
  - `crates/adlc-next/tests/cli/opencode_adapter.rs`
  - `crates/adlc/src/claude_code/tests.rs`
- Unchanged: the rules settle approvals outside a feedback round there.
  - `crates/adlc-next/tests/owner/main.rs`
- Unchanged: its test is about removal plans, not round plan needs.
  - `crates/adlc-next/tests/planning/planning.rs`

### Checks

Check 1: `cargo nextest run -p adlc-next feedback_round_test_first_change_goes_to_the_planner_without_a_question`
Check 2: `cargo nextest run -p adlc the_plan_route_follows_its_vectors`
Check 3: `cargo nextest run -p adlc the_plan_route_asks_without_a_usable_verdict`
Check 4: `cargo nextest run -p adlc a_passing_appendix_check_clears_its_plan_need`
Check 5: `cargo nextest run -p adlc the_plan_route_bounds_follow_their_vectors`
Check 6: `cargo nextest run -p adlc a_second_round_plan_need_asks_the_owner`
Check 7: `cargo nextest run -p adlc the_stop_decision_follows_its_vectors`
Check 8: `cargo nextest run -p adlc only_a_person_signs_a_round_plan_revision`
Check 9: `cargo nextest run -p adlc a_round_plan_revision_prompt_lists_its_records`
Check 10: `cargo nextest run -p adlc keep_the_plan_restores_the_plan_and_the_gate_passes_the_round`
Check 11: `cargo nextest run -p adlc edited_plan_files_ask_with_retry_and_stop`
Check 12: `cargo nextest run -p adlc a_plan_route_names_core_as_its_source`
Check 13: `cargo nextest run -p adlc post_plan_owner_wait_vectors`
