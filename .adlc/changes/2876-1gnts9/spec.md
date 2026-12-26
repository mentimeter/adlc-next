# Give the main agent each phase intro once and skip repeated status lines

## Intent

The owner should hear about each new phase once, and should not see the same status line twice. Today a phase move by the `planner` or `builder` gives the main agent no phase line ([#2876](https://github.com/mentimeter/adlc-next/issues/2876)). Also, a repeated reminder with no change gives a second, near-identical chat line ([#2879](https://github.com/mentimeter/adlc-next/issues/2879)).

## Done when

1. After the `builder` moves the run into a new phase, the main agent's next reply carries that phase's intro line, also when the open step is not the first step of the phase.
2. The main agent gets each phase intro once. Its later replies in the same phase carry no intro, also at the same step.
3. A `planner` or `builder` never gets a phase intro.
4. Two turn-end reminders in a row with no change in the run give at most one instruction to post a status line. The second reminder tells the agent to write no message to the owner about it.
5. Each new wait for a subagent still gets its one instruction to write a short wait line. (added by the planning agent)

## Behavior choices

- The core keeps one record per run of the last phase intro that the main agent got. A new main session after a resume does not get the current phase intro again.
- A repeated reminder still reaches the agent and still counts toward the reminder limit. Only its chat line is dropped, so a stuck agent still reaches the owner after three reminders.
- The rules apply to every harness, not only OpenCode.

## Out of scope

- Other progress messages, such as plan approval or the finish message.
- A change to the intro lines themselves or to the phase table.

## Changed tests

- `crates/adlc-next/tests/fixtures/human_gates_no_section.json`: five plan replies in a row repeat the P1 intro today; only the first keeps it.
- `crates/adlc-next/tests/planning/planning.rs`: `start_dispatches_the_planner` expects the P1 intro on `next`; it moves to the first reply that reaches the main agent, if `start` already carried it.

---

## Appendix

### Links

- `https://github.com/mentimeter/adlc-next/issues/2876`: read (from issue.md). Plan and done-when for the phase intro.
- `https://github.com/mentimeter/adlc-next/issues/2879`: read. Plan and done-when for repeated status lines; no comments.

### Changes

- [`crates/adlc-core/src/engine/packet.rs`](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/crates/adlc-core/src/engine/packet.rs#L1611-L1622): add `phaseIntro` when the open step's phase differs from the recorded phase of the last intro that the main agent got, instead of only at the first step of a phase. Keep the eval, open, `quiet` and subagent conditions. Check 1, Check 2, Check 3.
- [`crates/adlc-core/src/phase_intro.rs`](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/crates/adlc-core/src/phase_intro.rs#L53-L73): `for_step` takes the recorded phase as the previous phase. With no record, as in an older run state, it keeps the schedule's previous step. `line` stays as it is. Check 1.
- Run record: a new per-run record of the last intro phase, in the run state or a file in the run folder. Write it only when the reply reaches the main agent. Some callers build a packet and drop it, for example in [`crates/adlc-core/src/away.rs`](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/crates/adlc-core/src/away.rs#L348); those must not write it. Check 2.
- [`crates/adlc-core/src/engine/adapter.rs`](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/crates/adlc-core/src/engine/adapter.rs#L2402-L2452): a reminder after the first for the same try at a step (`later`) adds a fixed sentence beside `OWN_QUESTION`: nothing changed since the last reminder, so write no message to the owner about it. Check 4.
- [`crates/adlc-core/src/dispatch_wait.rs`](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/crates/adlc-core/src/dispatch_wait.rs#L18-L18): no change. `WAIT_NUDGE` stays once per issued dispatch through `told`. Check 5.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/docs/contract.md?plain=1#L18518-L18545): restate the `phaseIntro` conditions with the per-run record and the once rule. No check: docs.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/69faf2fed1009d6caa4997fadb2924220a9f4bc5/docs/contract.md?plain=1#L21584-L21585): add the no-message sentence to the "Each reminder after the first" rule. No check: docs.

### Implementation choices

- "No change" means the same open step and the same try, with the reminder count already above one. A returned dispatch or a counted refusal resets the count today, so a new state gets a plain reminder again.
- The intro uses the recorded phase for "again" lines: from P5 to P4 gives a P4 again line, from P1 or P3 to P4 gives the P4 line.

### Test plan

Test: `crates/adlc-core/src/phase_intro.rs`: table rows for `for_step` with a recorded phase: P1 or P3 to a later P4 step, P4 to P4, P5 to P4.
Test: `crates/adlc-next/tests/support/builder_session.rs`: in `second_signal_keeps_two_builder_dispatches`, a second main `next` in P4 has no intro; in `rust_fixture_one_builder_session_runs_from_test_first_to_mutation`, builder replies have none and the main agent's review reply has the P5 intro.
Test: `crates/adlc-next/tests/cli/adapter_ops.rs`: a row in `nudge_handover_opens_and_retries` with two turn ends in a row; only the second has the no-message sentence.
- Unchanged: the wait line once per dispatch is already covered.
  - `crates/adlc-core/src/dispatch_wait.rs`

### Checks

Check 1: `cargo nextest run -p adlc-core phase_intro`
Check 2: `cargo nextest run -p adlc-next --test lifecycle second_signal_keeps_two_builder_dispatches`
Check 3: `cargo nextest run -p adlc-next --test lifecycle rust_fixture_one_builder_session_runs_from_test_first_to_mutation`
Check 4: `cargo nextest run -p adlc-next --test cli nudge_handover_opens_and_retries`
Check 5: `cargo nextest run -p adlc-core dispatch_wait`
