# Print the finished message last

## Intent

When a run finishes with a pull request, the owner sees the "🎉 The run is finished." message and the pull request link. Today, follow-ups and other lines show below it. The message should be the very last thing the owner sees, so the end of the reply always shows the result.

## Done when

1. A finished run with a pull request and other lines, such as a draft hold line, shows those lines first and ends with the finished message.
2. In a full run to a pull request, the finished reply ends with the finished message and its pull request link.

## Behavior choices

- Message last: all other lines, such as review findings and the draft hold line, come first. The finished message and its pull request link end the reply. The contract section "The run end: the finished message" changes to match.
- A finished run with no other lines keeps the exact message it has today.
- Runs without a pull request link, eval runs and held pull requests keep their current replies. They have no finished message with a link.
- No new test: the existing finished-reply tests change to check the new order.

## Out of scope

- The words of the finished message and of each other line stay the same, except for words that name the order, such as "Then".
- The pull request description and its footer do not change.

## Changed tests

- `crates/adlc-next/tests/build/pull_request_step.rs`: `finished_message_names_the_draft_hold` checks that the message starts the reply; it must check that the message ends it.
- `crates/adlc-next/tests/lifecycle/full_lifecycle.rs`: the finished reply check uses a "starts with" test; it must check that the reply ends with the message.

---

## Appendix

### Links

- `https://github.com/mentimeter/adlc-next/pull/3068`: read. Its finished reply showed follow-ups below the finished message; data only.

### Changes

- [`crates/adlc/src/engine/packet.rs`](https://github.com/mentimeter/adlc-next/blob/3a06d5c5f1a196dad82913f53ff4fc08a2500a6e/crates/adlc/src/engine/packet.rs#L65-L121): `finished_instruction` builds the exact message first, then appends the signing, "Decided without you" and draft hold lines. Keep the message apart, collect the other lines first, and put the message at the end with words such as "Last, end your reply with this exact message". When no other line exists, return today's text unchanged. Check 1, Check 2.
- [`crates/adlc/src/engine/packet.rs`](https://github.com/mentimeter/adlc-next/blob/3a06d5c5f1a196dad82913f53ff4fc08a2500a6e/crates/adlc/src/engine/packet.rs#L188-L217): `packet_body` appends the mutation error, review findings, premortem items and local servers after the finished instruction. These lines must also come before the message, for example by passing them into `finished_instruction` or by moving the message to the end after they are appended. Reword leads that start with "Then" so they read well before the message. Check 1, Check 2.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/3a06d5c5f1a196dad82913f53ff4fc08a2500a6e/docs/contract.md?plain=1#L9556-L9569): "The run end: the finished message" says other sentences follow the message. Change it: the other lines come first, and the message ends the reply. No check: docs are not tested.

### Implementation choices

- The eval reply, the reply without a pull request link and the held pull request reply keep their order: they hold no finished message with a link.

### Test plan

- Test: `crates/adlc-next/tests/build/pull_request_step.rs`
- Test: `crates/adlc-next/tests/lifecycle/full_lifecycle.rs`
- Unchanged: they use the word packet for review packets, not the finished reply.
  - `crates/adlc-next/tests/review/review.rs`
  - `crates/adlc-review/tests/it/binary_files.rs`
  - `crates/adlc-review/tests/it/external_packs.rs`
  - `crates/adlc-review/tests/it/harness.rs`
  - `crates/adlc-review/tests/it/round.rs`
  - `crates/adlc-review/tests/it/scrub.rs`
  - `crates/adlc-review/tests/it/team_rules.rs`
  - `crates/adlc-review/tests/support/lint_packet.rs`
- CI runs `cargo fmt` and `cargo clippy -- -D warnings`.

### Checks

Check 1: `cargo nextest run -p adlc-next finished_message_names_the_draft_hold`
Check 2: `cargo nextest run -p adlc-next rust_fixture_runs_every_step_to_a_pull_request`
