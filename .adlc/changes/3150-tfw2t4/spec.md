# Mark the pull request ready again after a merge conflict fix

## Intent

When the run branch conflicts with the default branch, ADLC tells the agent to turn a ready pull request back into a draft. After the conflict fix, the run finishes and the pull request stays a draft.

This change makes the run ask the agent to mark it ready again before it finishes. See [issue 3150](https://github.com/mentimeter/adlc-next/issues/3150).

## Done when

1. A run told the agent to turn its ready pull request into a draft because of a conflict. After a clean fix, the step refuses the draft and tells the agent to run `gh pr ready <n>`. When the pull request is ready again, the step passes.

## Behavior choices

- Agent runs gh pr ready: the step refuses the draft and tells the agent to run `gh pr ready <n>`. It reuses the existing draft refusal and adds no GitHub write.
- The run asks to mark the pull request ready again only when the run itself asked to turn it into a draft. A draft that the owner made, or one that was a draft before the conflict, stays as it is.
- An open decision for the owner still keeps the pull request a draft. The new rule does not override it.
- A fix that adds new lines still keeps the draft until its own review round finishes. That round's final check then asks to mark the pull request ready.

## Out of scope

- ADLC marks the pull request ready through GitHub itself.
- The undo request for open decisions, which already has its own rule.

## Changed tests

- `crates/adlc-next/tests/build/pull_request_step.rs`: the case where an unpushed fix on a ready pull request first asks for the draft. It now expects the request to mark the pull request ready after the push, then a pass.

---

## Appendix

### Links

- [`crates/adlc/src/pull_request_step.rs`](https://github.com/mentimeter/adlc-next/blob/4f1be89c447676797ad8708acf29ad5b15d580c7/crates/adlc/src/pull_request_step.rs#L225-L260): `ready_refusal` refuses a draft only when `opened_draft` names this pull request. Changes.
- [`crates/adlc/src/pull_request_step.rs`](https://github.com/mentimeter/adlc-next/blob/4f1be89c447676797ad8708acf29ad5b15d580c7/crates/adlc/src/pull_request_step.rs#L1286-L1323): `base_sync_conflict_refusal` names `gh pr ready <n> --undo` for a ready pull request. Changes.
- [`crates/adlc/src/pull_request_step.rs`](https://github.com/mentimeter/adlc-next/blob/4f1be89c447676797ad8708acf29ad5b15d580c7/crates/adlc/src/pull_request_step.rs#L1588-L1599): the edited-resolution undo refusal. Changes.
- [`crates/adlc/src/pull_request_step.rs`](https://github.com/mentimeter/adlc-next/blob/4f1be89c447676797ad8708acf29ad5b15d580c7/crates/adlc/src/pull_request_step.rs#L1680-L1699): the unpushed-resolution undo refusal. Changes.
- [`crates/adlc/src/pull_request_step.rs`](https://github.com/mentimeter/adlc-next/blob/4f1be89c447676797ad8708acf29ad5b15d580c7/crates/adlc/src/pull_request_step.rs#L1750-L1762): the call to `ready_refusal` after base sync. Unchanged.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/4f1be89c447676797ad8708acf29ad5b15d580c7/docs/contract.md?plain=1#L9691-L9702): §6 base-sync conflict rules. Changes.
- [`crates/adlc-next/tests/build/pull_request_step.rs`](https://github.com/mentimeter/adlc-next/blob/4f1be89c447676797ad8708acf29ad5b15d580c7/crates/adlc-next/tests/build/pull_request_step.rs#L3455-L3478): `base_sync_conflict_asks_the_agent_to_resolve`, the unpushed ready case. Changes.

### Changes

- `crates/adlc/src/pull_request_step.rs`: each base-sync refusal that names `gh pr ready <n> --undo` (conflict, edited resolution, unpushed resolution) appends a `draft-undo` event with the pull request number to `log.jsonl`. `ready_refusal` also refuses a draft when `log.jsonl` holds a `draft-undo` event for this number and `expected_draft` is `Some(false)`. The refusal keeps its current words: `Run \`gh pr ready <n>\`, then call done.` Check 1.
- `docs/contract.md`: §6 says that after a refusal names `--undo` for a conflict, the final check refuses the draft and names `gh pr ready <n>` once the run wants it ready. Check 1.
- `crates/adlc-next/tests/build/pull_request_step.rs`: in `base_sync_conflict_asks_the_agent_to_resolve`, after the push of the unpushed resolution, a draft pull request gets `gh pr ready 7`, and a ready one passes. The existing mechanical case keeps showing that a draft with no undo request passes. Check 1.

### Implementation choices

- Use the run's `log.jsonl` for the record, not `base-sync-conflict.json`: ADLC clears that file when the resolution is accepted.
- Reuse the existing draft refusal text so the agent and tests see one wording.

### Test plan

Test: `crates/adlc-next/tests/build/pull_request_step.rs`

- Extend `base_sync_conflict_asks_the_agent_to_resolve` with the steps of Done when 1: conflict on a ready pull request, undo, clean fix, draft refused with `gh pr ready 7`, ready passes.
- Unchanged: these files only name the module or the step, and the plan does not change what they expect:
  - `crates/adlc-next/tests/build/main.rs`
  - `crates/adlc-next/tests/lifecycle/lifecycle.rs`
  - `crates/adlc-next/tests/planning/eval.rs`
  - `crates/adlc-next/tests/planning/plan_review.rs`
  - `crates/adlc/src/pull_request_step/test_proof/tests.rs`
- CI runs `cargo fmt`, `cargo clippy` and the affected tests.

### Checks

Check 1: `cargo nextest run -p adlc-next --test build pull_request_step::base_sync_conflict_asks_the_agent_to_resolve`
