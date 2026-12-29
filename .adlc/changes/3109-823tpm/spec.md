# Route a plan need in a feedback round without a route question

## Intent

A feedback round can need a new plan. Today ADLC asks the owner to pick a route, then asks for a signature. ADLC now picks the route from its records and asks only when no rule decides. The owner still signs each revised plan. See [issue #3109](https://github.com/mentimeter/adlc-next/issues/3109).

## Done when

1. A round whose picked item names a test from the test phase that changed goes from the refused `build` to the planner with no owner question.
2. A report that names a picked item goes to the planner after `owner-needed`, and counts a try after `agent-fix`.
3. With no judge, or with no usable verdict, the owner gets today's question.
4. A failed Appendix check that the agent fixes does not block the next `done` of the round.
5. After the one automatic round with a need still open, ADLC starts the revision with no question.
6. A second plan need after the automatic revision asks the owner.
7. A reached run round limit or cost limit asks the owner. ADLC never stops the run on this path.
8. Repository rules, express approval and a leader chat cannot sign a revised plan in a feedback round.
9. The approval text names each need, changed test from the test phase, picked item and changed `Done when` check. The planner writes none of it.
10. `Keep the plan` restores the plan files, signs nothing and opens `build` again. The pull request check passes the round.
11. An agent that changes the plan files gets a question with `retry` and `stop` after its automatic round, not an ended run.
12. The change request holds the picked items. The run log and the round file name ADLC as the source of the route.
13. The contract describes the new rules, with matching vectors.

## Behavior choices

- The route and `Keep the plan` are always on, with no setting. Owner: Always on, no setting.
- Each round gets one automatic round of tries and one automatic revision, and both count against the run's limits. Owner: One automatic retry round and one automatic revision, both counted in rounds.perRun and the cost limit, then ask the owner.
- Plan files that the agent edited never offer `revise plan`. Owner: it gets the same bound and then asks with retry and stop; it never offers revise plan.
- After a signed revision or `Keep the plan`, the round's `build` gets new tries.
- `Keep the plan` is an answer, not a new command.
- The agent lists the items that it left for the owner when it finishes the round's `build`.

## Out of scope

- Starting the revision at the reopen for a picked design-change item. Owner: Not in this issue; a separate change.
- Proof files that do not match the approved records keep their owner-only `revise plan`.

## Changed tests

- `crates/adlc/src/stop_point.rs`: the stop decision vector test reads the new lines.
- `crates/adlc/src/owner_waits.rs`: the owner-wait vectors gain the new answer and cause.
- `crates/adlc/src/engine.rs`: rows for a second need, edited plan files, `Keep the plan` and the route's source.
- `crates/adlc/src/approval_request.rs`: the repeat approval rows gain the round reason and its records.
- `crates/adlc/src/approve.rs`: rows where rules, express approval and a leader chat refuse a round revision.
- `crates/adlc/src/reopen.rs`: a row for the items that the agent left.
- `crates/adlc/src/plan_route/tests.rs`: the route, bounds and cleared Appendix need, through `round_scope` and `appendix_failed_this_round`.
- `crates/adlc-next/tests/passes_gate/run_passes_gate.rs`: the one new end-to-end test.

---

## Appendix

### Links

- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc/src/round_scope.rs`: read, at the run base. It holds the needs and reads a failed Appendix check from the run log.
- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc/src/build_steps.rs`: read, at the run base. It refuses the round's build.
- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc/src/stop_point.rs`: read, at the run base. It decides a stop at a round limit.
- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc/src/decision_judge.rs`: read, at the run base. It sorts a blocker report.
- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc/src/reopen.rs`: read, at the run base. Its build instruction names the two ways.
- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc/src/signals.rs`: read, at the run base. `reopen_plan_before_build` queues the approval.

The run base already holds the build of the earlier approved plan, `.adlc/changes/3109-jtysj7`. This plan keeps its outcomes and checks. Files that change or matter:

- [`crates/adlc/src/plan_route.rs`](https://github.com/mentimeter/adlc-next/blob/4a541558cff8806013442c70eb7684dfe116464d/crates/adlc/src/plan_route.rs#L1-L240): changes. The route table and the bounds.
- [`crates/adlc/src/engine/plan_route.rs`](https://github.com/mentimeter/adlc-next/blob/4a541558cff8806013442c70eb7684dfe116464d/crates/adlc/src/engine/plan_route.rs#L1-L546): changes. Applies a route: revision, automatic round, question, `Keep the plan`.
- [`crates/adlc/src/engine/done.rs`](https://github.com/mentimeter/adlc-next/blob/4a541558cff8806013442c70eb7684dfe116464d/crates/adlc/src/engine/done.rs#L1245-L1340): changes. Calls the route at a report.
- [`crates/adlc/src/round_scope.rs`](https://github.com/mentimeter/adlc-next/blob/4a541558cff8806013442c70eb7684dfe116464d/crates/adlc/src/round_scope.rs#L17-L140): changes. Causes and the change request.
- [`crates/adlc/src/round_scope.rs`](https://github.com/mentimeter/adlc-next/blob/4a541558cff8806013442c70eb7684dfe116464d/crates/adlc/src/round_scope.rs#L742-L765): changes. `appendix_failed_this_round`.
- [`crates/adlc/src/build_steps.rs`](https://github.com/mentimeter/adlc-next/blob/4a541558cff8806013442c70eb7684dfe116464d/crates/adlc/src/build_steps.rs#L1038-L1110): changes. The round build refusals.
- [`crates/adlc/src/stop_point.rs`](https://github.com/mentimeter/adlc-next/blob/4a541558cff8806013442c70eb7684dfe116464d/crates/adlc/src/stop_point.rs#L81-L140): changes. `decide_with_route`.
- [`crates/adlc/src/signals.rs`](https://github.com/mentimeter/adlc-next/blob/4a541558cff8806013442c70eb7684dfe116464d/crates/adlc/src/signals.rs#L3597-L3700): changes. `planRevision` with needs and source.
- [`crates/adlc/src/approval_request.rs`](https://github.com/mentimeter/adlc-next/blob/4a541558cff8806013442c70eb7684dfe116464d/crates/adlc/src/approval_request.rs#L551-L700): changes. The round revision prompt.
- [`crates/adlc/src/approve.rs`](https://github.com/mentimeter/adlc-next/blob/4a541558cff8806013442c70eb7684dfe116464d/crates/adlc/src/approve.rs#L1902-L1970): changes. Express and leader approval refuse a round revision.
- [`crates/adlc/src/approve.rs`](https://github.com/mentimeter/adlc-next/blob/4a541558cff8806013442c70eb7684dfe116464d/crates/adlc/src/approve.rs#L2201-L2230): changes. The rules refuse a round revision.
- [`crates/adlc/src/engine/owner_ask.rs`](https://github.com/mentimeter/adlc-next/blob/4a541558cff8806013442c70eb7684dfe116464d/crates/adlc/src/engine/owner_ask.rs#L53-L75): changes. The `Keep the plan` choice.
- [`crates/adlc/src/reopen.rs`](https://github.com/mentimeter/adlc-next/blob/4a541558cff8806013442c70eb7684dfe116464d/crates/adlc/src/reopen.rs#L126-L126): changes. `BUILD_INSTRUCTION`.
- [`crates/adlc/src/decision_judge.rs`](https://github.com/mentimeter/adlc-next/blob/4a541558cff8806013442c70eb7684dfe116464d/crates/adlc/src/decision_judge.rs#L77-L111): matters. The blocker verdicts.
- [`crates/adlc-next/src/verbs.rs`](https://github.com/mentimeter/adlc-next/blob/4a541558cff8806013442c70eb7684dfe116464d/crates/adlc-next/src/verbs.rs#L182-L196): changes. `done --items`.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/4a541558cff8806013442c70eb7684dfe116464d/docs/contract.md?plain=1#L10840-L10930): changes. "Round scope" and "Plan revision in a feedback round".
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/4a541558cff8806013442c70eb7684dfe116464d/docs/contract.md?plain=1#L20051-L20230): changes. The automatic retry, the unresolved end and owner waits after planning.

### Changes

- `crates/adlc/src/plan_route.rs`, `conformance/vectors/run-state/plan-route.jsonl`: the route rows, the fallback and the bounds, as a pure function and vectors. Check 2, Check 3, Check 5.
- `crates/adlc/src/round_scope.rs`: cause `round-plan-edited`; an Appendix need holds only while the latest round build fails it; the change request quotes needs, items and report. Check 4, Check 12.
- `crates/adlc/src/build_steps.rs`, `crates/adlc/src/engine/done.rs`, `crates/adlc/src/engine/plan_route.rs`: refusals name the two ways; the route queues a revision, an automatic round or a question. Check 1, Check 6, Check 11.
- `crates/adlc/src/stop_point.rs`: limits on the new causes ask instead of ending. Check 7.
- `crates/adlc/src/signals.rs`: `planRevision` holds `cause`, `needs`, `at` and `by: "core"`, and clears build tries. Check 12.
- `crates/adlc/src/approval_request.rs`: prompt bullets from records and the plan diff. Check 9.
- `crates/adlc/src/approve.rs`: no rules, express or leader approval of a round revision. Check 8.
- `crates/adlc/src/engine/owner_ask.rs`, `crates/adlc/src/owner_waits.rs`, `crates/adlc/src/remote_run.rs`: `Keep the plan` restores the plan in a new commit and opens build. Check 10, Check 13.
- `crates/adlc/src/reopen.rs`, `crates/adlc/src/claude_mcp.rs`, `crates/adlc-next/src/verbs.rs`, `crates/adlc-next/src/cli.rs`, `crates/adlc-next/src/completion.rs`, `crates/adlc-schema/src/lib.rs`: `items` on `done` at a round build. No check: a behavior choice; a `reopen.rs` row covers it.
- `docs/contract.md`: the sections that the issue names. Check 13 covers its vectors.

### Implementation choices

- Log event `plan-route` with `by: "core"`, `route`, `row` and `needs`.
- The round record keeps `planRoute: {retries, revisions, left}`.
- `owner-needed` maps to `revise`; `agent-fix` maps to `retry`.
- A repeat `done` on an unchanged checkout with an open need falls back to `revise` once.
- When failed checks are flagged, a failed Appendix check in a round is flagged too.

### Test plan

Test: `crates/adlc/src/plan_route/tests.rs`, `conformance/vectors/run-state/plan-route.jsonl`, `crates/adlc-next/tests/passes_gate/run_passes_gate.rs`

- The end-to-end test runs check 1 through the planner, a person's approval, the round build and the gate. Only that sequence shows the gate reads the approval before the first round build.
- Unchanged: the gate already compares the plan at the round's base and head.
  - `crates/adlc-gate/tests/it/gate.rs`
- Unchanged: proof file mismatches keep the owner's `revise plan`.
  - `crates/adlc/src/file_reconcile.rs`
  - `crates/adlc-next/tests/signals/signals.rs`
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
- Unchanged: they check the tool text outside a feedback round, with no `items` text.
  - `crates/adlc-next/tests/cli/opencode_adapter.rs`
  - `crates/adlc/src/claude_code/tests.rs`
- Unchanged: it sets an empty round scope field for review commands, which this plan does not touch.
  - `crates/adlc-next/tests/review/review_listed_commands.rs`
- Unchanged: remote approvals outside a feedback round keep their rules.
  - `crates/adlc-next/tests/owner/main.rs`
- CI runs `cargo fmt --check` and `cargo clippy -- -D warnings`.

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
