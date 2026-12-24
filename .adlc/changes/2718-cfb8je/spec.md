# Show P4 Build in the main session title while one builder writes tests and code

## Intent

When one builder writes the tests and then the code in one session, its own title reads `P3–P4 · Tests + code`. The main session title still reads `P3 Test` for that whole time. The owner wants the main title to read `P4 Build` in that case, so it matches the work that the session does.

## Done when

1. In a run where one builder writes the tests and the code, the main session title names `P4 Build` while the tests are written.
2. In a run where two builders split the tests and the code, the main session title still names `P3 Test` while the tests are written.

## Behavior choices

- The whole main session title changes, also while it waits for the owner or shows a running check. Owner: Whole agent session.
- Only the title changes. The phase that step replies, the dashboard and the run report show stays `P3 Test`. Owner: Title only.

## Out of scope

- The title of the builder's own session, which stays `P3–P4 · Tests + code`.
- The step-to-phase table and the phase introduction line.

## Changed tests

- `crates/adlc-next/tests/support/builder_session.rs`: the joined and the split builder tests gain an assertion on the main session title at the test-writing step.

## Outside states

- OpenCode or OpenChamber — sets the main session title from the reply: it shows `P4 Build` during the joined test-writing step. Test: `crates/adlc-next/tests/support/builder_session.rs`
- A harness without session titles — ignores the title in the reply: nothing changes. Cannot happen: the core only changes the title text, and adapters that show it stay as they are.

---

## Appendix

### Links

- [`crates/adlc-core/src/engine/session_titles.rs`](https://github.com/mentimeter/adlc-next/blob/dee83caee7b98e731b5f2cfd44049ef78f9dd4d1/crates/adlc-core/src/engine/session_titles.rs#L150-L181): changes. `title_with` picks the open step that sets the phase of every main session title, including the running-check title.
- [`crates/adlc-core/src/session_title.rs`](https://github.com/mentimeter/adlc-next/blob/dee83caee7b98e731b5f2cfd44049ef78f9dd4d1/crates/adlc-core/src/session_title.rs#L306-L358): matters. `root_title` turns the step into its phase label.
- [`crates/adlc-core/src/build_steps.rs`](https://github.com/mentimeter/adlc-next/blob/dee83caee7b98e731b5f2cfd44049ef78f9dd4d1/crates/adlc-core/src/build_steps.rs#L215-L224): matters. `joined` decides whether one builder continues from `test-first` into `build`.
- [`crates/adlc-core/src/engine/packet.rs`](https://github.com/mentimeter/adlc-next/blob/dee83caee7b98e731b5f2cfd44049ef78f9dd4d1/crates/adlc-core/src/engine/packet.rs#L1042-L1046): matters. The joined builder's dispatch title uses the same `joined` test.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/dee83caee7b98e731b5f2cfd44049ef78f9dd4d1/docs/contract.md?plain=1#L32660-L32662): changes. The root title rule names the phase of the open step; it gains the joined exception.
- [`crates/adlc-next/tests/support/builder_session.rs`](https://github.com/mentimeter/adlc-next/blob/dee83caee7b98e731b5f2cfd44049ef78f9dd4d1/crates/adlc-next/tests/support/builder_session.rs#L591-L605): changes. The joined and split builder tests.

### Changes

- `crates/adlc-core/src/engine/session_titles.rs`: when the open step is `test-first` and `build_steps::joined` holds for the run, the main title uses the phase of `build`. Check 1, Check 2.
- `docs/contract.md`: the root title paragraph says that the joined `test-first` step shows `P4 Build`. No check: docs.
- `crates/adlc-next/tests/support/builder_session.rs`: assert the main session title at `test-first` in both tests. Check 1, Check 2.

### Implementation choices

- Map the step for the title only, in `title_with`. `root_title` and the shared phase table stay as they are, so `stepPhase`, the dashboard and the run report keep `P3 Test`.

### Test plan

Test: `crates/adlc-next/tests/support/builder_session.rs`

- Unchanged: a run on a fixed step table never joins, so its title stays `P3 Test`.
  - `crates/adlc-next/tests/it/lifecycle.rs`

### Checks

Check 1: `cargo nextest run -p adlc-next one_builder_session_runs_from_test_first_to_mutation`
Check 2: `cargo nextest run -p adlc-next second_signal_keeps_two_builder_dispatches`
