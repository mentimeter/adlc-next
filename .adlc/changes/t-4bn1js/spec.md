# Show the pull request link in the finished message

## Intent

When a run finishes, the owner wants a short, clear message with the pull request link. Today the message has no link and adds a mutation preview line that the owner does not need. This change uses the owner's preferred two-line format.

## Done when

1. A finished run with an open pull request tells the agent to send an exact message. It is "🎉 The run is finished.", a blank line, then "🔗 Pull request: " and the URL.
2. When mutation testing was off for the run, the finished message has no "Mutation testing did not run" line.
3. The finished message has no line about the pull request artifacts, such as the run report link.
4. When a finished run has no pull request because the pull request is on hold, the message and its next action stay as they are today. (added by the planning agent)

## Behavior choices

- A run without a recorded pull request URL keeps the plain "Tell the owner the run is finished." text. The new format needs a URL.
- An eval run keeps its "not certified" text. Eval runs open no pull request.
- The "mutation did not complete" line stays. It reports a failure, not the preview that the owner asked to remove.
- Other later lines, such as review findings, still follow the two-line message. Only the artifact line goes, as the owner chose.
- The artifact links stay in the pull request description and on its Artifacts tab.

## Out of scope

- The mutation line in the gate comment and the pull request description.
- Other run-end text, such as review findings, risk check items and local servers.
- Artifact publishing, and the artifact line that other commands print.

## Changed tests

- `crates/adlc-core/tests/it/full_lifecycle.rs`: the run-to-pull-request scenario now checks the exact two-line message with the recorded URL, and that no artifact line follows.
- `crates/adlc-core/tests/it/run_passes_gate.rs`: the mutation-off test now checks that the finished message has no mutation preview line.

---

## Appendix

### Links

- `https://github.com/mentimeter/adlc-next/pull/2645/`: read. The owner's example URL only; that pull request is about an unrelated test fix.

### Changes

- [`crates/adlc-core/src/engine/packet.rs`](https://github.com/mentimeter/adlc-next/blob/3797dd435eb583c364fd52d0fe05b4a302217b75/crates/adlc-core/src/engine/packet.rs#L54-L67): a new helper reads `url` from `pull-request.json` in the run folder. `finished_instruction` uses it to build the exact two-line message when the run is not eval and a URL exists. Check 1, Check 4.
- [`crates/adlc-core/src/engine/packet.rs`](https://github.com/mentimeter/adlc-next/blob/3797dd435eb583c364fd52d0fe05b4a302217b75/crates/adlc-core/src/engine/packet.rs#L166-L177): `packet_body` no longer appends `statements::mutation_off_line` to a finished instruction. The pull request guide still uses that function. Check 2.
- [`crates/adlc-core/src/engine/packet.rs`](https://github.com/mentimeter/adlc-next/blob/3797dd435eb583c364fd52d0fe05b4a302217b75/crates/adlc-core/src/engine/packet.rs#L185-L192): `packet_body` no longer appends `pull_request_step::artifacts::notice` to a finished instruction. The function stays, because [`tour.rs`](https://github.com/mentimeter/adlc-next/blob/3797dd435eb583c364fd52d0fe05b4a302217b75/crates/adlc-core/src/pull_request_step/tour.rs#L999) uses it. Check 3.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/3797dd435eb583c364fd52d0fe05b4a302217b75/docs/contract.md?plain=1#L8948-L8950): "`pull-request`: artifacts" says the finished reply does not list the artifacts. The new finished-message section says no artifact line follows. No check: docs.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/3797dd435eb583c364fd52d0fe05b4a302217b75/docs/contract.md?plain=1#L7083-L7088): "Mutation: preview" says the off line does not appear in a finished instruction. A new section "The run end: the finished message" before [the local servers section](https://github.com/mentimeter/adlc-next/blob/3797dd435eb583c364fd52d0fe05b4a302217b75/docs/contract.md?plain=1#L8159) gives the exact message and the URL source. No check: docs.

### Test plan

Test: `crates/adlc-core/tests/it/full_lifecycle.rs`
Test: `crates/adlc-core/tests/it/run_passes_gate.rs`

- Unchanged: the held scenario already asserts the plain finished text and its next action.
  - `crates/adlc-core/tests/it/full_lifecycle.rs`
- Unchanged: these tests check other packets or review rounds, not the finished message.
  - `crates/adlc-core/tests/it/review.rs`
  - `crates/adlc-review/tests/it/binary_files.rs`
  - `crates/adlc-review/tests/it/external_packs.rs`
  - `crates/adlc-review/tests/it/harness.rs`
  - `crates/adlc-review/tests/it/round.rs`
  - `crates/adlc-review/tests/it/scrub.rs`
  - `crates/adlc-review/tests/it/team_rules.rs`
  - `crates/adlc-review/tests/support/lint_packet.rs`

### Checks

Check 1: `cargo nextest run -p adlc-core rust_fixture_runs_every_step_to_a_pull_request`
Check 2: `cargo nextest run -p adlc-core mutation_off_records_not_run_evidence_that_passes_verify`
Check 3: `cargo nextest run -p adlc-core typescript_fixture_runs_every_step_to_a_pull_request`
Check 4: `cargo nextest run -p adlc-core held_pull_request_finishes_after_certificate`
