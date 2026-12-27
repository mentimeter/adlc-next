# Keep a pull request's draft state in sync with the run

## Intent

A run can finish while its pull request is still a draft, even when nothing holds it as one. This change keeps the instruction to mark the pull request ready, and checks the draft state before the run ends. See [issue #2944](https://github.com/mentimeter/adlc-next/issues/2944).

## Done when

1. When the run opened the pull request as a draft, nothing holds it as a draft, and the owner's draft setting is off, the final check refuses the draft. The refusal names the command that marks it ready. The check passes once the pull request is ready.
2. When an open decision holds the pull request as a draft, the final check accepts the draft, and no instruction tells the agent to mark it ready.
3. After the description passes for a draft that the run opened, the next step still tells the agent to mark the pull request ready. It does so only when the first instruction did too.
4. A draft pull request that the run did not open still passes the final check.

## Behavior choices

- The new refusal covers only a draft that the run opened before review. A draft that someone else opened, such as the author's draft in a run on an existing branch, keeps passing.
- When the owner's draft setting is on, the final check accepts both a draft and a ready pull request, as it does today.
- When the owner kept open decisions as built at a feedback round, the final check accepts both states, as it does today.

## Out of scope

- Turning a ready pull request back into a draft because of the owner's draft setting. The owner may mark it ready by hand.
- Changing how the run opens the early draft.

## Changed tests

- `crates/adlc-next/tests/build/pull_request_step.rs`: new tests of the final check and of the passed-description reply join this file.

---

## Appendix

### Links

- [`crates/adlc/src/pull_request_step.rs`](https://github.com/mentimeter/adlc-next/blob/39f53b04d9d9fe926c76e043dc71a306fd628d1b/crates/adlc/src/pull_request_step.rs#L174-L200): `ready_refusal` returns `None` at once for a draft. Changes.
- [`crates/adlc/src/pull_request_step.rs`](https://github.com/mentimeter/adlc-next/blob/39f53b04d9d9fe926c76e043dc71a306fd628d1b/crates/adlc/src/pull_request_step.rs#L301-L380): `instruction` and `brief` decide the draft state and name `gh pr ready`. Changes: the decision moves to a shared helper.
- [`crates/adlc/src/pull_request_step.rs`](https://github.com/mentimeter/adlc-next/blob/39f53b04d9d9fe926c76e043dc71a306fd628d1b/crates/adlc/src/pull_request_step.rs#L1246-L1258): the final check calls `ready_refusal`. Changes.
- [`crates/adlc/src/pull_request_step/guide.rs`](https://github.com/mentimeter/adlc-next/blob/39f53b04d9d9fe926c76e043dc71a306fd628d1b/crates/adlc/src/pull_request_step/guide.rs#L982-L1000): the passed-description reply names only `gh pr edit`. Changes.
- [`crates/adlc/src/engine/done.rs`](https://github.com/mentimeter/adlc-next/blob/39f53b04d9d9fe926c76e043dc71a306fd628d1b/crates/adlc/src/engine/done.rs#L1483-L1492): passes the opened draft to `save_description`. May change.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/39f53b04d9d9fe926c76e043dc71a306fd628d1b/docs/contract.md?plain=1#L9326-L9326): "A draft counts." Changes.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/39f53b04d9d9fe926c76e043dc71a306fd628d1b/docs/contract.md?plain=1#L9415-L9422): the early draft at `pull-request`. Changes.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/39f53b04d9d9fe926c76e043dc71a306fd628d1b/docs/contract.md?plain=1#L34590-L34592): `pullRequest.draft`, "The check already accepts a draft." Changes.

### Changes

- `crates/adlc/src/pull_request_step.rs`: add one helper that gives the expected draft state from the open decisions, the kept-as-built round and `pullRequest.draft`. `brief` uses it. The final check refuses a draft from `opened_draft` when the helper wants it ready, with next `Run \`gh pr ready <n>\`, then call done.` Check 1, Check 2, Check 4.
- `crates/adlc/src/pull_request_step/guide.rs`: `save_description` appends `, then run \`gh pr ready <n>\`` to the `gh pr edit` next step when the helper wants it ready. Check 3.
- `docs/contract.md`: the final check refuses a run-opened draft that the run wants ready; the passed-description reply keeps `gh pr ready`. Check 1, Check 3.

### Implementation choices

- The helper reads the run settings the same way the `pull-request` instruction does, so the instruction, the passed-description reply and the final check agree.

### Test plan

- Test: `crates/adlc-next/tests/build/pull_request_step.rs` — new table test of the final check over run-opened draft, hold, setting and kept-as-built rows; new test of the passed-description reply for an early draft.
- Unchanged: they call the pull request step with a ready pull request, a hold or an author's draft, which keep their results.
  - `crates/adlc-next/tests/build/main.rs`
  - `crates/adlc-next/tests/lifecycle/lifecycle.rs`
  - `crates/adlc-next/tests/planning/eval.rs`
  - `crates/adlc-next/tests/planning/plan_review.rs`
  - `crates/adlc/src/pull_request_step/test_proof/tests.rs`
- Unchanged: `crates/adlc-next/tests/build/pull_request_step.rs`: its existing tests keep their results; the new tests join this file.

### Checks

Check 1: `cargo nextest run -p adlc-next --test build pull_request_step::the_final_check_follows_the_draft_state_of_the_run`
Check 2: `cargo nextest run -p adlc-next --test build pull_request_step::a_design_change_keeps_the_pull_request_a_draft`
Check 3: `cargo nextest run -p adlc-next --test build pull_request_step::a_passed_description_keeps_the_ready_step_of_an_early_draft`
Check 4: `cargo nextest run -p adlc pull_request_step::tests::draft_open_pr_passes_and_repository_comparison_ignores_case`
