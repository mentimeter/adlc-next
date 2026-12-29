# Do not ask what to change when the request has a link

## Intent

A start request that holds a link already names the work. ADLC must not ask the owner "What should this run change?" for such a request. It should ask only when neither the request nor the chat says what to do. See [issue #3094](https://github.com/mentimeter/adlc-next/issues/3094).

## Done when

1. A start request that holds a web link starts the run and sends it to planning, with no question about what to change. This holds even when the agent marks the request as naming no change.
2. A short request with no link, such as "New run", still asks what the run should change. (added by the planning agent)

## Out of scope

- The planner's own questions. A planner may still ask the owner about a request that it cannot read.
- Recovering a link that never reached ADLC. In the reported run, ADLC received only the word "Pull", and the chat held no link. If the chat app drops a link before the start call, ADLC may still ask.

## Changed tests

- `conformance/vectors/planning/start-context.jsonl`: one new row for a link request that the agent marks as naming no change.

---

## Appendix

### Links

- `https://github.com/mentimeter/adlc-next/issues/3094`: read. The reported run's request reached ADLC as the single word `Pull`; the session's stored owner message is also only `Pull`, with no attachment.

### Changes

- [`crates/adlc/src/start_goal.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc/src/start_goal.rs#L26-L46): `names_no_change` returns false when the request holds an http or https link (`links::find`) or an issue reference (`named_issue::first`, `named_issue::linear_key`). The `requestKind: no-change` flag and the new-run phrase list then have no effect. Check 1, Check 2.
- [`crates/adlc/src/engine/start.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc/src/engine/start.rs#L861-L868): no change. It reads `names_no_change` for both the question and the go-ahead path, so a link request is an ordinary request on both. No check: no edit.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/docs/contract.md?plain=1#L18259-L18278): the new-run request rule says that a request with a link or an issue reference is never a new-run request. No check: docs.
- [`conformance/vectors/planning/start-context.jsonl`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/conformance/vectors/planning/start-context.jsonl#L19-L22): a new row, request `Pull https://example.org/tasks/42` with `requestKind` `no-change`, expects no question and a planner dispatch. The rows for `New run` stay. Check 1, Check 2.

### Implementation choices

- Use the existing link finder and issue parsers, so "holds a link" means the same as for linked material and named issues.
- Use a non-GitHub link in the vector, so the row needs no `gh` stand-in and no origin check.

### Test plan

Test: `crates/adlc-next/tests/planning/start_context.rs` runs each row of `start-context.jsonl`.

- Unchanged: the runner already reads `requestKind` and `asksGoal`.
  `crates/adlc-next/tests/planning/start_context.rs`

### Checks

Check 1: `cargo nextest run -p adlc-next start_context_vectors`
Check 2: `cargo nextest run -p adlc-next start_context`
