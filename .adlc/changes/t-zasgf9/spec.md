# Show the owner and reviewers when a run uses an old core

## Intent

An owner ran a full run on a three-day-old core. They believed they had updated, because the update question defaulted to No and nothing warned about the old build. This change closes all three gaps (D2).

## Done when

1. At the branch install question of `adlc-next update`, Enter installs (D1). Enter installs everywhere: the release and reinstall questions also install on Enter (D3). `n` or `no` cancels. End of input, or no terminal, installs nothing.
2. At run start, the owner sees one warning when any newer build exists in the core's own source (D4, D5). A release core compares with the newest release. A branch core compares with main.
3. The warning names both dates and the update command. The run still starts. Without a network, or without a known core date, there is no warning.
4. The run record keeps the build time of each core that ran the run. (added by the planning agent)
5. The version line always shows the build day in place of the run day, when the build day is known (D6). Otherwise it shows the run day, as today.

## Behavior choices

- A release core gets its date from its own release. A branch core gets its date from its build commit.
- The run-start check asks GitHub at most once an hour on each machine, with a short time limit. Eval runs skip it.

## Out of scope

- Blocking a run on an old core, or updating the core automatically.
- A warning for a core without a known date, such as a local build.

## Changed tests

- `crates/adlc-core/src/update.rs`: in the yes-or-no table, Enter now means yes; end of input stays no.
- `crates/adlc-core/src/stale_core.rs`: two new table tests cover when the run-start warning shows and when it stays silent.
- `crates/adlc-core/src/pull_request_step/version_line.rs`: rows with a build time show the build day; rows without one keep the run day.
- `conformance/vectors/run-state/run-stats.jsonl`: the vector that drops `commitTime` now keeps it.

---

## Appendix

### Links

- [`crates/adlc-core/src/update.rs`](https://github.com/mentimeter/adlc-next/blob/ffc7fe2e9573bee556eb9baf107b8abb1e3f333e/crates/adlc-core/src/update.rs#L844-L885) (changes): `ask` treats Enter as no; `install_branch` asks `[y/N]`.
- [`crates/adlc-core/src/update.rs`](https://github.com/mentimeter/adlc-next/blob/ffc7fe2e9573bee556eb9baf107b8abb1e3f333e/crates/adlc-core/src/update.rs#L270-L277) (changes): the release question asks `[y/N]`; the reinstall question at lines 420–424 does too.
- [`crates/adlc-core/src/stale_core.rs`](https://github.com/mentimeter/adlc-next/blob/ffc7fe2e9573bee556eb9baf107b8abb1e3f333e/crates/adlc-core/src/stale_core.rs#L282-L334) (changes): the start notices and the update route text.
- [`crates/adlc-core/src/engine/start.rs`](https://github.com/mentimeter/adlc-next/blob/ffc7fe2e9573bee556eb9baf107b8abb1e3f333e/crates/adlc-core/src/engine/start.rs#L1540-L1556) (changes): where start joins its notices.
- [`crates/adlc-core/src/pull_request_step/version_line.rs`](https://github.com/mentimeter/adlc-next/blob/ffc7fe2e9573bee556eb9baf107b8abb1e3f333e/crates/adlc-core/src/pull_request_step/version_line.rs#L10-L67) (changes): the line reads only the run's end day.
- [`crates/adlc-core/src/run_stats/parts.rs`](https://github.com/mentimeter/adlc-next/blob/ffc7fe2e9573bee556eb9baf107b8abb1e3f333e/crates/adlc-core/src/run_stats/parts.rs#L52-L53) (changes): `cores` drops the writer's `commitTime`.
- [`crates/adlc-core/src/writer.rs`](https://github.com/mentimeter/adlc-next/blob/ffc7fe2e9573bee556eb9baf107b8abb1e3f333e/crates/adlc-core/src/writer.rs#L18-L44) (stays): the writer already holds `commitTime`.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/ffc7fe2e9573bee556eb9baf107b8abb1e3f333e/docs/contract.md?plain=1#L9066-L9070) (changes): the branch question rules. Also lines 9037 and 9059, which point at these rules, 7404 (version line), 13853–13856 (`cores`) and 9226–9241 (start notices).
- [`conformance/vectors/run-state/run-stats.jsonl`](https://github.com/mentimeter/adlc-next/blob/ffc7fe2e9573bee556eb9baf107b8abb1e3f333e/conformance/vectors/run-state/run-stats.jsonl#L10-L10) (changes): its note says `commitTime` is not kept.

### Changes

- `update.rs`: `ask` treats Enter as yes. The branch, release and reinstall questions show `[Y/n]`. End of input and a missing `/dev/tty` stay no. Check 1.
- `stale_core.rs`: a pure function takes the core's date and source, and the newest date of that source, and returns the notice or nothing. Any newer date gives the notice. A wrapper reads the dates through `gh` with a short time limit, caches the answer for an hour in the user folder, and turns any failure into nothing. Check 2, Check 3.
- `engine/start.rs`: adds the notice to the start reply, after the other core notices; skips it in eval runs. Check 2.
- `run_stats/parts.rs`: each `cores` entry keeps `commitTime` when the writer has one. Check 4.
- `version_line.rs`: reads the last core's `commitTime`; when it has one, the date in brackets is that UTC day in place of the run's end day. Check 5.
- `docs/contract.md`: the branch, release and reinstall questions show `[Y/n]` and Enter means yes; a new start notice section; `cores` keeps `commitTime`; the version line rule. No check: docs.

### Implementation choices

- The notice reads like "This core is from Dec 18; main is from Dec 21. Run adlc-next update main --yes in the shell." A release core names `adlc-next update <tag> --yes`.
- Tests of start never call the network: the wrapper is skipped when the core runs under test, and the pure function carries the cases.

### Test plan

- Test: `crates/adlc-core/tests/it/pull_request_step.rs`: a record whose last core has `commitTime` gives a description whose version line shows the build day, not the run day.
- The table `old_core_notice_names_dates_and_route` in `stale_core.rs` has rows for a branch core and a release core behind their source, and at their source's newest date. A second table, `old_core_notice_is_silent_without_dates`, has rows for an unknown core date and no answer from GitHub.
- Unchanged: the other start notices keep their behavior.
  - `crates/adlc-core/tests/it/run_writer.rs`

### Checks

Check 1: `cargo nextest run -p adlc-core update::tests::yes_and_no`
Check 2: `cargo nextest run -p adlc-core stale_core::tests::old_core_notice_names_dates_and_route`
Check 3: `cargo nextest run -p adlc-core stale_core::tests::old_core_notice_is_silent_without_dates`
Check 4: `cargo nextest run -p adlc-core run_stats_vectors_pass`
Check 5: `cargo nextest run -p adlc-core version_line::tests`
