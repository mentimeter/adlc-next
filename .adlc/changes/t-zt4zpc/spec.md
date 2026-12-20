# Keep plan questions and their answers short

## Intent

Plan questions and their answer options are often too long to read at a glance. The owner wants them held to the same plain-English length rules that the plan text already follows. The request's screenshot is not available to the planning agent, so the questions below confirm the scope.

## Done when

1. The core refuses an unanswered plan question whose text, option effect or reason runs past its length target. The refusal names the question and the target to aim for.
2. The planning agent's instructions state the length targets for question text, each option's effect and the reason.

## Behavior choices

- The targets reuse the plan text targets: at most 25 words per sentence, and at most 50 words for the question text. Each effect and the reason aim for one sentence of at most 25 words.
- The core refuses only past the same margin of about 30% that the plan text uses, so a few extra words cost no extra round.
- A question that already has an answer is not refused again.
- Option labels keep their current limit of five words.

## Out of scope

- How the question page, forms or chat lay out question text, such as line breaks or lists.
- The chat agent's own replies to the owner.
- The length rules of the plan text itself.

## Changed tests

- `crates/adlc-ticket/tests/it/recommended.rs`: new table rows for long text, effects and reasons; the helper takes recorded answers.
- `crates/adlc-core/tests/it/planning.rs`: the expected question shape in the instructions gains the targets.
- `crates/adlc-core/tests/support/normal_start_packet.json`: the saved first instructions gain the targets.
- `crates/adlc-core/tests/fixtures/human_gates_no_section.json`: the saved first instructions gain the targets.

---

## Appendix

### Links

- [`crates/adlc-ticket/tests/it/recommended.rs`](https://github.com/mentimeter/adlc-next/blob/9cbd32b6d2c80d090d6d424f42a535de4404b2f6/crates/adlc-ticket/tests/it/recommended.rs#L285-L454): the table of question rules.
- [`crates/adlc-core/tests/it/planning.rs`](https://github.com/mentimeter/adlc-next/blob/9cbd32b6d2c80d090d6d424f42a535de4404b2f6/crates/adlc-core/tests/it/planning.rs#L837-L864): the expected instruction lines.

- [`crates/adlc-ticket/src/plan.rs`](https://github.com/mentimeter/adlc-next/blob/9cbd32b6d2c80d090d6d424f42a535de4404b2f6/crates/adlc-ticket/src/plan.rs#L522-L780): `questions` reads and checks each question; it has no length check today.
- [`crates/adlc-ticket/src/plan.rs`](https://github.com/mentimeter/adlc-next/blob/9cbd32b6d2c80d090d6d424f42a535de4404b2f6/crates/adlc-ticket/src/plan.rs#L945-L972): `check_step_with_coverage` loads questions at the questions and approval stages and knows the recorded answers.
- [`crates/adlc-ticket/src/spec/readability.rs`](https://github.com/mentimeter/adlc-next/blob/9cbd32b6d2c80d090d6d424f42a535de4404b2f6/crates/adlc-ticket/src/spec/readability.rs#L149-L163): `SENTENCE_WORDS` and `PARAGRAPH_WORDS` hold the target and the refusal limit.
- [`crates/adlc-core/src/planning.rs`](https://github.com/mentimeter/adlc-next/blob/9cbd32b6d2c80d090d6d424f42a535de4404b2f6/crates/adlc-core/src/planning.rs#L226-L229): `BRIEF` states the `questions.json` shape with the option and label limits.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/9cbd32b6d2c80d090d6d424f42a535de4404b2f6/docs/contract.md?plain=1#L958-L987): "Concerns about the request" lists the question rules.

### Changes

- `crates/adlc-ticket/src/plan.rs`: after `questions` passes, `check_step_with_coverage` checks each question without a recorded answer. It counts words in `text`, each sentence of `text`, each `effect` and `reason`, against the constants in `readability.rs`. Over a limit, it refuses with `Question D<n>: <field> has <count> words, over the limit of <limit>.` and a next action that names the target. All problems go into one refusal. Check 1.
- `crates/adlc-ticket/src/spec/readability.rs`: reuse `SENTENCE_WORDS` and `PARAGRAPH_WORDS`; expose the sentence splitter or a word counter only if the check needs it. Check 1.
- `crates/adlc-core/src/planning.rs`: the `questions.json` shape in `BRIEF` reads `text≤50words`, `effect≤25words` and `reason≤25words`, built from the constants where the brief allows. Check 2.
- `docs/contract.md`: add the question length targets and the refusal to "Concerns about the request". No check: docs.

### Implementation choices

- Attach the targets to the schema tokens without spaces, such as `effect≤25words`, so the brief word count does not grow past `MAX_BRIEF_WORDS`.
- Check lengths only for unanswered questions, so a re-plan that keeps an answered question is never blocked by it. Questions with `askedByAgent: true` and no answer are checked like others.

### Test plan

- Test: `crates/adlc-ticket/tests/it/recommended.rs`, rows in `labels_markers_lists_and_limits`:
  - text of 64 words passes; 65 words is refused;
  - one sentence of 32 words passes; 33 words is refused;
  - an effect of 33 words is refused; a reason of 33 words is refused;
  - an over-limit question that already has an answer passes.
- Test: `crates/adlc-core/tests/it/planning.rs`, `planner_brief_preserves_answer_and_check_instructions` expects the new schema line.
- Unchanged: `crates/adlc-review/tests/it/round.rs`: its `BRIEF` is the review crate's own constant, not the planning one.
- Unchanged: `crates/adlc-ticket/tests/it/main.rs`: it only lists the `readability` module.
- Unchanged: `crates/adlc-ticket/tests/it/readability.rs`: its questions are short, so the new length check passes them.

### Checks

Check 1: `cargo nextest run -p adlc-ticket labels_markers_lists_and_limits`
Check 2: `cargo nextest run -p adlc-core planner_brief_preserves_answer_and_check_instructions`
