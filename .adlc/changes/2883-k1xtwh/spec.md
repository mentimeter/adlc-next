# Keep a light run light when its only owner step is an agreed decision

## Intent

A light run now moves to full when the start context holds agreed decisions. The run then adds a risk check and a failing test first. An agreed decision asks for an owner step, not for more risk checks. This change keeps such a run light, with one plan approval. See [issue 2883](https://github.com/mentimeter/adlc-next/issues/2883).

## Done when

1. A light run with an agreed decision that is linked to a spec section, and no other level cause, stays light. It holds a plan approval and shows no raise notice.
2. The pull request check accepts that run as light. With an added signal that has a level effect, it requires full or deep, as now.
3. Only spec-linked agreed decisions count: a decision with no spec section link adds no plan approval and does not change the level.
4. The plan approval of a linked agreed decision reuses the existing `planApproval.owner-decision` human gate; no new gate.

## Behavior choices

- Agreed decisions cost light + plan approval: the run stays light and adds only a plan approval.
- One shared rule used by both the core and the pull request check decides when an agreed decision counts.
- A decision that the owner answered at the questions step keeps its current rules.
- Follow the gate setting: the repository's `planApproval.owner-decision` value decides who approves, as for a planner question. Under the standard or autonomous preset, the rules can approve, so the owner may not see the agreed decisions.

## Out of scope

- The size notice text and its cause names.
- The express lane, which applies only to full runs.
- The issue's start note about filing the issue, which is done.

## Changed tests

- `crates/adlc-next/tests/planning/start_context.rs`: the approval walk also checks the level, the raise notices and the run without a linked decision.
- `conformance/vectors/planning/start-context.jsonl`: new vector lines; the existing approval lines may need a link so they still reach plan approval.
- `crates/adlc-gate/tests/it/gate.rs`: new table rows for an agreed decision, with and without a risk signal.
- `crates/adlc-signals/src/gates.rs`: new rows in the approval gate table test.

---

## Appendix

### Links

- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc-core/src/signals.rs`: read, at the run base. The light check refuses any ticket decision without `owner-decision`.
- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc-gate/src/checks.rs`: read, at the run base. The gate copy of the same check.

### Changes

- Shared rule in [`crates/adlc-ticket/src/approval.rs`](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/crates/adlc-ticket/src/approval.rs#L637-L643): a function over the ticket decisions (from [`ticket::decisions`](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/crates/adlc-ticket/src/ticket.rs#L141-L157)). It reports (a) whether a `by: context` decision has `specSection` set, and (b) whether every decision is allowed on the light path: empty, `owner-decision` present, or every decision is `by: context`. Check 3.
- Core light check in [`crates/adlc-core/src/signals.rs`](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/crates/adlc-core/src/signals.rs#L4838-L4859): `decisions_ok` and `plan_asks` use the shared rule. Check 1.
- Core step schedule in [`crates/adlc-core/src/signals.rs`](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/crates/adlc-core/src/signals.rs#L4962-L4975) and [`reopens_approval`](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/crates/adlc-core/src/signals.rs#L3196-L3220): a linked agreed decision inserts `plan-approval`, like `## Changed tests`. Check 1.
- Gate light check in [`crates/adlc-gate/src/checks.rs`](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/crates/adlc-gate/src/checks.rs#L1121-L1148): same rule for `plan_asks` and the decisions test; the approval gates at [L1228](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/crates/adlc-gate/src/checks.rs#L1228) include the cause. Check 2.
- [`approval_gates`](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/crates/adlc-signals/src/gates.rs#L615-L638) adds `planApproval.owner-decision` for a linked agreed decision, once, even with the `owner-decision` signal. Callers pass the cause: [`approve.rs`](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/crates/adlc-core/src/approve.rs#L2076-L2099), [`human_gates.rs`](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/crates/adlc-core/src/human_gates.rs#L377-L427), [`planning.rs`](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/crates/adlc-core/src/planning.rs#L1858-L1862), [`signing.rs`](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/crates/adlc-core/src/signing.rs#L151-L210). Check 4.
- Contract: [§5 "Run levels"](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/docs/contract.md?plain=1#L2357-L2362) and [§7.2 "Agreed decisions"](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/docs/contract.md?plain=1#L17708-L17724) name the new cause. No check: docs.
- Vectors in [`conformance/vectors/planning/start-context.jsonl`](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/conformance/vectors/planning/start-context.jsonl#L12-L14); new `expect` keys need the vector schema in [`crates/adlc-schema/src/lib.rs`](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/crates/adlc-schema/src/lib.rs#L2312-L2331). Check 1.

### Implementation choices

- The rule lives in `adlc-ticket`, which both the core and the gate already depend on.
- "No spec link" means `specSection` null, in practice `noChange: true` after planning.

### Test plan

- Test: `crates/adlc-ticket/tests/it/approval.rs` — new table test `agreed_decisions_count_for_the_level_only_with_a_spec_link`: linked, unlinked, mixed with an owner answer, empty.
- Test: `crates/adlc-next/tests/planning/start_context.rs` — vectors for a light run with a linked agreed decision (light, plan approval, no raise) and with only unlinked ones (light, no plan approval).
- Test: `crates/adlc-gate/tests/it/gate.rs` — rows "light agreed decision with a plan approval" and "light agreed decision with a risk signal".
- Unchanged: they match a searched name only; they do not test the light check or approval gates.
  - `crates/adlc-next/tests/cli/test_scopes.rs`
  - `crates/adlc-next/tests/signals/signals.rs`
  - `crates/adlc-next/tests/owner/main.rs`

### Checks

Check 1: `cargo nextest run -p adlc-next --test planning start_context_vectors`
Check 2: `cargo nextest run -p adlc-gate --test it a_signal_after_approval_keeps_the_approval_of_the_same_plan_contract`
Check 3: `cargo nextest run -p adlc-ticket --test it agreed_decisions_count_for_the_level_only_with_a_spec_link`
Check 4: `cargo nextest run -p adlc-signals approval_gates_follow_the_signals_that_add_plan_approval`
