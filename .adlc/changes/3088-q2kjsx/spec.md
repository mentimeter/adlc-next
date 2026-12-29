# Show owner questions in the OpenCode question prompt

## Intent

In OpenCode, most owner questions arrive as chat text, and the owner must type a word such as `retry`. Only planner and measurement questions use the question prompt. This change shows every owner question that waits for an answer in the prompt, with its options as choices, so OpenCode works like Claude Code. See [issue 3088](https://github.com/mentimeter/adlc-next/issues/3088).

## Done when

1. In OpenCode, the question prompt shows each owner question that a run waits on, with each option and its effect. This covers retry-or-stop questions after failed tries, agent blockers, and link, host, issue, ignore-file, failing-test and intent questions.
2. The three questions before a run starts offer the question prompt too, and the owner's pick answers that same question.
3. A free-text question shows its one option, if it has one, and records the owner's typed answer as their own words.
4. Without the prompt, or with away answers on, every one of these questions still works through a chat answer.
5. The contract's `questionPrompt` section lists which questions get the prompt.

## Behavior choices

- The plan approval keeps its own approval prompt, and owner confirmations keep their page. Review decisions that need the owner stay on the confirmation page.
- With away answers on, no prompt shows, as today: an open prompt would stop the away answer from firing.
- A question with more than 4 options or long labels stays in chat, as today.
- A leader chat's forwarded prompt stays for planner questions only.
- Each prompt entry names its question, so an answer goes back to the right question even when the question's name is too long for the prompt's header.

## Out of scope

- Claude Code's native prompt and its hook.
- New questions, or new options on existing questions.
- Answers that the prompt records by itself: the agent still submits each answer.

## Changed tests

- `crates/adlc-next/tests/planning/owner_wait_vectors.rs`: rows for each run question kind and its prompt.
- `crates/adlc-next/tests/planning/start_context.rs`: the three questions before a run carry the prompt.
- `crates/adlc-next/tests/planning/planning.rs`: chat fallback rows for the new question kinds.
- `crates/adlc-conformance/tests/it/planning.rs`: a free-text row in the prompt contract.

---

## Appendix

### Links

- [`crates/adlc/src/engine.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc/src/engine.rs#L4657-L4756): `question_surface` refuses any open handover or approval; `question_prompt` builds planner entries only. Changes.
- [`crates/adlc/src/engine.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc/src/engine.rs#L4905-L4926): `measure_prompt` already uses a fixed header plus `questionIds`. Pattern to reuse.
- [`crates/adlc/src/engine/packet.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc/src/engine/packet.rs#L521-L563): picks the prompt only at `questions`, else the measurement prompt. Changes.
- [`crates/adlc/src/engine/packet.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc/src/engine/packet.rs#L1728-L1752): a blocker strips `questionPrompt`. Changes for a main-agent holder; a subagent holder still hands back.
- [`crates/adlc/src/native_question.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc/src/native_question.rs#L41-L55): which questions Claude Code asks natively; review handovers excluded. Reference only.
- [`crates/adlc/src/engine/leader_wait.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc/src/engine/leader_wait.rs#L575-L585): filters to planner questions before `question_prompt`. Unchanged.
- [`crates/adlc/src/start_goal.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc/src/start_goal.rs#L87-L103): pre-run goal reply. Changes.
- [`crates/adlc/src/worktree/choice.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc/src/worktree/choice.rs#L199-L213): branch-or-new reply. Changes.
- [`crates/adlc/src/retroactive/pending.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc/src/retroactive/pending.rs#L64-L74): commits-or-new reply. Changes.
- [`crates/adlc/src/engine/start.rs`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/crates/adlc/src/engine/start.rs#L860-L930): calls the pre-run askers; passes the start request's capabilities. Changes.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/b9ee9c91c0e037680c01d9f478e10c52f10b70e9/docs/contract.md?plain=1#L19309-L19351): "Packet field: `questionPrompt`". Changes.

### Changes

- `crates/adlc/src/engine.rs`: split the surface rule. Planner questions keep today's rule at `questions`. A new owner-question prompt covers `handover-*` (not review-like), blockers, `link-`, `mcp-`, `host-`, named-issue, ignore-file, test-report, `not-run-*` and the retroactive intent `D1`, at any step. It never covers `approval-*`, marked agent questions or `inChat` questions. Entries use a short fixed header and `questionIds`, like `measure_prompt`. Check 1, Check 3.
- `crates/adlc/src/engine/packet.rs`: attach the new prompt outside `questions` and add the form, fallback and reply sentences to the instruction. Keep a blocker's prompt for a main-agent holder. Check 1, Check 4.
- `crates/adlc/src/start_goal.rs`, `crates/adlc/src/worktree/choice.rs`, `crates/adlc/src/retroactive/pending.rs`, `crates/adlc/src/engine/start.rs`: add `questionPrompt` with `questionIds` to the pre-run replies and their `peek` replies when the start request reported `questions` and away answers are off. Answer routing is unchanged. Check 2.
- `docs/contract.md`: list which questions get the prompt, the header and `questionIds` rule, and the pre-run replies. Check 5.

### Implementation choices

- The OpenCode `question` header is short, and the pre-run ids hold a 64-character nonce. So the header stays a short label, and `questionIds` maps each entry to its id.
- A free-text question lists its options, possibly none; the harness adds the typed answer, which the agent submits as `reply`.

### Test plan

Test: `crates/adlc-next/tests/planning/owner_wait_vectors.rs` with rows in `conformance/vectors/planning/owner-ask.jsonl`.
Test: `crates/adlc-next/tests/planning/start_context.rs` with lines in `conformance/vectors/planning/start-context.jsonl`.
Test: `crates/adlc-conformance/tests/it/planning.rs`.
Test: `crates/adlc-next/tests/planning/planning.rs`.
- Unchanged: the leader chat's forwarded prompt stays for planner questions only.
  - `adapters/opencode/test/leader-route.test.mjs`
  - `crates/adlc-next/tests/owner/remote_run.rs`
- Unchanged: `crates/adlc-conformance/tests/it/openchamber_approval.rs`: the plan approval prompt does not change.
- Unchanged: the tool guard rules do not change.
  - `crates/adlc-paths/tests/it/owner_question_surfaces.rs`
  - `crates/adlc-paths/tests/it/main.rs`
- Unchanged: `crates/adlc/src/claude_code/tests.rs`: Claude Code's native prompt does not change.
- Unchanged: these files only share common words such as `packet`, `choice` or `pending` with the plan.
  - `crates/adlc-mutator/tests/it/run_loop.rs`
  - `crates/adlc-next/tests/cli/init.rs`
  - `crates/adlc-next/tests/review/review.rs`
  - `crates/adlc-packs/tests/it/lint_core_vectors.rs`
  - `crates/adlc-packs/tests/it/rule_pack_vectors.rs`
  - `crates/adlc-packs/tests/it/visual_check_vectors.rs`
  - `crates/adlc-review/tests/it/binary_files.rs`
  - `crates/adlc-review/tests/it/external_packs.rs`
  - `crates/adlc-review/tests/it/harness.rs`
  - `crates/adlc-review/tests/it/main.rs`
  - `crates/adlc-review/tests/it/round.rs`
  - `crates/adlc-review/tests/it/scrub.rs`
  - `crates/adlc-review/tests/it/team_rules.rs`
  - `crates/adlc-review/tests/support/lint_packet.rs`

CI runs `cargo fmt` and `cargo clippy -- -D warnings`.

### Checks

Check 1: `cargo nextest run -p adlc-next --test planning owner_wait_vectors::ask_vectors`
Check 2: `cargo nextest run -p adlc-next --test planning start_context::start_context_vectors`
Check 3: `cargo nextest run -p adlc-conformance --test it planning::question_prompt_contract`
Check 4: `cargo nextest run -p adlc-next --test planning planning::questions_stay_in_chat_without_a_form_or_with_away_on`
Check 5: pull-request: the diff of `docs/contract.md` lists, under "Packet field: `questionPrompt`", which questions get the prompt and the `questionIds` rule.
