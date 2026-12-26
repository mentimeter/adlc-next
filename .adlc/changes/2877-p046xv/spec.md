# Show each owner notice once and premortem items with their cover status

## Intent
The owner should see each message once, and should not read already-covered risks as open questions. The level-change notice shows once at plan approval, and the finished message gives each risk-check item its cover status ([issue #2877](https://github.com/mentimeter/adlc-next/issues/2877), [issue #2878](https://github.com/mentimeter/adlc-next/issues/2878)).

## Done when
1. A run that moves from light to full at planning shows the "This run now needs more checks" notice once at plan approval. The approval text keeps it; the reply does not ask the agent to post it again.
2. The finished message gives each risk-check item its cover status. A covered item names its test and is not open. A dismissed item shows its reason. An item without a cover record shows as unrecorded.

## Behavior choices
- Only the reply that asks for plan approval leaves out the level-change notice. An earlier reply, such as one with planning questions, still posts it.
- Other notices, such as the first level notice and the repository-limit notice, still post in that reply.
- Covered risk-check items show in one short line that names their tests. Dismissed and unrecorded items show as open for the owner.
- When the cover record is missing or not valid, every item shows as unrecorded (added by the planning agent).

## Out of scope
- The list of risk-check items in the status and finished replies keeps its shape: the issue asks only for the finished message.
- Progress updates and the draft hold: other pull requests hold them.

## Changed tests
- `crates/adlc-core/src/state.rs`: the level-notice table gets a row for a reply that asks for plan approval.
- `crates/adlc-core/src/premortem_step.rs`: the owner-list test becomes a table with covered, dismissed and unrecorded rows.

---

## Appendix

### Links
- `https://github.com/mentimeter/adlc-next/issues/2877`: read, from the run's issue copy.
- `https://github.com/mentimeter/adlc-next/issues/2878`: read, with `gh`; no comments.

### Changes
- [`size_notice.rs`](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/crates/adlc-core/src/engine/size_notice.rs#L332-L404) `update`: when `reply["step"]` is `plan-approval`, the relay leaves out each raise notice (the ones also in `st.size_raises`), because [`approval_notice`](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/crates/adlc-core/src/engine/size_notice.rs#L316-L329) puts every raise in the approval text. Pending raises still clear. With no notice left, the reply has no `sizeNotices` and no relay order. Check 1.
- [`premortem_step.rs`](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/crates/adlc-core/src/premortem_step.rs#L523-L538) `sentence`: reads the run folder copy of the cover record with [`read_cover`](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/crates/adlc-core/src/premortem_step.rs#L633-L648) and validates it with [`covered`](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/crates/adlc-core/src/premortem_step.rs#L575-L631). It joins each item with entry N: covered with `by`, dismissed with `reason`, or unrecorded. It gives one short covered part and one numbered open part. Check 2.
- [`packet.rs`](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/crates/adlc-core/src/engine/packet.rs#L197-L205): the finished lead tells the agent to name covered items in one line and list dismissed and unrecorded items as open. It keeps "its words, not checked facts". Check 2.
- [`contract.md`](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/docs/contract.md?plain=1#L2366-L2382) level notices: the plan-approval reply holds no raise in `sizeNotices`; the approval text holds it. [The premortem Owner bullet](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/docs/contract.md?plain=1#L3097-L3098): the finished instruction gives each item its cover status. No check: docs.

### Implementation choices
- The step test reads `reply["step"]`, which [`dispatch.rs`](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/crates/adlc-core/src/engine/dispatch.rs#L2064-L2073) sets before it calls `update`. The flow in `crates/adlc-next/tests/fixtures/human_gates_no_section.json` posts the raise at step `plan` and not at `plan-approval`, so it stays the same.
- Text from the cover record is data in the instruction, like the item text.

### Test plan
- Test: `crates/adlc-core/src/state.rs`
- Test: `crates/adlc-core/src/premortem_step.rs`
- Unchanged: these tests assert raise notices at steps other than `plan-approval`.
  - `crates/adlc-next/tests/signals/signals.rs`
  - `crates/adlc-next/tests/fixtures/human_gates_no_section.json`
- Unchanged: `crates/adlc-next/tests/planning/planning.rs`: it checks the first level notice at `start` and the approval notice of an unattended session, which the plan keeps.
- Unchanged: these tests call `premortem_step` helpers for the dispatch, the answer check, the items file or stats, which the plan does not change.
  - `crates/adlc-next/tests/planning/premortem.rs`
  - `crates/adlc-next/tests/dashboard/learn.rs`
  - `crates/adlc-next/tests/planning/eval.rs`
- Unchanged: these tests name `packet` or `dispatch` only as review, model or harness modules, which the plan does not touch.
  - `crates/adlc-models/tests/it/main.rs`
  - `crates/adlc-next/tests/review/review.rs`
  - `crates/adlc-review/tests/it/binary_files.rs`
  - `crates/adlc-review/tests/it/duplicates.rs`
  - `crates/adlc-review/tests/it/external_packs.rs`
  - `crates/adlc-review/tests/it/harness.rs`
  - `crates/adlc-review/tests/it/provenance.rs`
  - `crates/adlc-review/tests/it/round.rs`
  - `crates/adlc-review/tests/it/scrub.rs`
  - `crates/adlc-review/tests/it/team_rules.rs`
  - `crates/adlc-review/tests/support/lint_packet.rs`

### Checks
Check 1: `cargo nextest run -p adlc-core state::tests::the_previous_signals_digest_ends_once_the_file_matches`
Check 2: `cargo nextest run -p adlc-core premortem_step::tests::owner_sees_the_accepted_items_in_order`
