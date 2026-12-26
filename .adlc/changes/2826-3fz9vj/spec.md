# Run the remaining time-limit tests on the shared clock

## Intent

Tests still wait in real time for limits that product code reads from the system clock. This change moves every product clock read to the shared clock, and lets tests move or shorten each fixed limit. It ships the rest of [issue #2826](https://github.com/mentimeter/adlc-next/issues/2826).

## Done when

1. Product code reads time only through the shared clock. A lint check in CI refuses a new direct read, and each kept direct read names its reason.
2. The diff reader still caches a file's hash only when its times are more than two seconds old. Its test moves a manual clock and does not sleep.
3. The GitHub token lookup still stops `gh` at three seconds. Its test moves a manual clock and does not wait three real seconds.
4. Tests that start the core as a separate process set short limits for the 15-second Git start check, the doctor probes and the zsh check.
5. The four tests that the issue names still pass with a time budget that starts at their command.
6. No test sleeps or waits for a real deadline longer than one second, except one kept real test per mechanism. The pull request lists the kept tests, and each deleted duplicate with the test that still covers it.
7. The converted tests keep every assertion about behaviour. The pull request lists each converted test with the assertions it keeps.
8. CI test-seconds for the converted tests go down. The pull request lists each test's time before and after.

## Behavior choices

- No new test: in production the shared clock returns the system clock, and every limit keeps its value. The converted tests cover the new seams.
- Short limits come from a test-build limit setting. A release build has no code that reads it.
- A fake command that must wait writes a ready file and waits for a release file. It does not sleep for a limit.

## Out of scope

- New limit values. Every limit keeps its production value and its boundary.
- The JavaScript adapter tests. Their timers are short guards, not waits for a limit.

## Changed tests

- `crates/adlc-signals/src/diff.rs`: the file-settle test moves a manual clock instead of sleeping.
- `crates/adlc-core/src/github_token.rs`: the three-second test moves a manual clock; the slow fake `gh` writes a start marker.
- `crates/adlc-evidence/src/git_deadline_tests.rs`: the stopped-git tests use ready files and short deadlines; one real test stays.
- `crates/adlc-next/tests/cli/opencode_adapter.rs`: the stuck-git start tests set a short Git start limit.
- `crates/adlc-next/tests/cli/doctor.rs`: the stalled `gh` test sets short doctor limits.
- `crates/adlc-next/tests/cli/completion.rs`: the slow zsh test sets a short zsh limit.
- `crates/adlc-packs/src/mutation/coverage_tests.rs`: fake commands that sleep 5 s wait for a release file.
- `crates/adlc-packs/src/mutation/recheck_tests.rs`: fake commands that sleep 5 s wait for a release file.
- `crates/adlc-packs/src/mutation/switched_tests.rs`: fake builds that sleep 4 s wait for a release file.
- `crates/adlc-packs/src/mutation/command_runner_tests.rs`: the 30 s and 60 s sleeps become release files.
- `crates/adlc-packs/tests/support/mutation_step_packs.rs`: the 30 s helper sleeps become release files.

## Outside states

- gh auth token — answers in time: the lookup returns the token. Test: `crates/adlc-next/tests/cli/doctor.rs`
- gh auth token — does not answer: the lookup stops gh and times out. Test: `crates/adlc-next/tests/cli/doctor.rs`
- git — stalls during start: start refuses with a Git timeout and leaves no run. Test: `crates/adlc-next/tests/cli/opencode_adapter.rs`
- zsh — answers slowly or is missing: doctor tells the two apart. Test: `crates/adlc-next/tests/cli/completion.rs`
- File system times — a file changed less than two seconds before the read: the reader does not cache its hash. Test: `crates/adlc-signals/tests/it/git_diff.rs`

---

## Appendix

### Links

- [`crates/adlc-base/src/clock.rs`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-base/src/clock.rs#L116-L172): `now`, `system_now`, `now_ms`, `since`, `poll_slice`, `wait_until`. Unchanged except the reasoned direct reads.
- [`Cargo.toml`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/Cargo.toml#L13-L17): workspace lints. Changes.
- [`.github/workflows/ci.yml`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/.github/workflows/ci.yml#L99-L104): the clippy steps. Changes: a trust-root file.
- [`crates/adlc-core/src/engine.rs`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-core/src/engine.rs#L497-L514): the 15-second Git start limit. Changes.
- [`crates/adlc-core/src/engine.rs`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-core/src/engine.rs#L4983-L4987): `now_millis`. Changes.
- [`crates/adlc-core/src/doctor.rs`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-core/src/doctor.rs#L99-L115): `GITHUB_READ_LIMIT`, `VERSION_LIMIT`. Changes.
- [`crates/adlc-core/src/completion.rs`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-core/src/completion.rs#L97-L98): `ZSH_LIMIT`. Changes.
- [`crates/adlc-core/src/github_token.rs`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-core/src/github_token.rs#L11-L111): `TIMEOUT` and the poll loop. Changes.
- [`crates/adlc-core/src/github_token.rs`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-core/src/github_token.rs#L515-L541): the three-second test and the kept 150 ms test. The first changes.
- [`crates/adlc-signals/src/diff.rs`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-signals/src/diff.rs#L1724-L1741): `Stamp::settled` and `SETTLE`. Unchanged.
- [`crates/adlc-signals/src/diff.rs`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-signals/src/diff.rs#L1977-L2026): the test that sleeps past `SETTLE`. Changes.
- [`crates/adlc-next/src/completion.rs`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-next/src/completion.rs#L249-L253): `now_millis`. Changes.
- [`crates/adlc-evidence/src/git_deadline_tests.rs`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-evidence/src/git_deadline_tests.rs#L1-L60): stand-in git that sleeps 30 s. Changes.
- [`crates/adlc-next/tests/cli/opencode_adapter.rs`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-next/tests/cli/opencode_adapter.rs#L2276-L2405): the stuck-git start tests. Changes.
- [`crates/adlc-packs/tests/support/advance.rs`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-packs/tests/support/advance.rs#L6-L45): `AdvanceAfter`, the pattern to copy. Unchanged.
- [`docs/testing.md`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/docs/testing.md?plain=1#L21-L29): time limits in tests. Changes.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/docs/contract.md?plain=1#L34874-L34876): the test-build-only step table setting, the model for the limit setting. Changes.

### Changes

- `clippy.toml` (new), `Cargo.toml`, `.github/workflows/ci.yml`: `disallowed-methods` lists `Instant::now`, `Instant::elapsed`, `SystemTime::now` and `SystemTime::elapsed`. The workspace lint stays allowed for test targets; a new CI step denies it over library and binary targets. Check 1.
- Every file under `crates/*/src` that reads the system clock outside a test module: read `adlc_base::clock` instead; poll loops sleep `poll_slice` of the time left. A kept direct read, such as the clock itself or a unique temp-folder name, carries `#[expect(clippy::disallowed_methods, reason = "...")]`. `adlc-signals` and `adlc-gate` gain a direct `adlc-base` dependency. Check 1.
- `crates/adlc-signals/src/diff.rs`: the read start time comes from `clock::system_now`; the test advances a `Manual` clock past `SETTLE`. Check 2.
- `crates/adlc-core/src/github_token.rs`: the deadline reads `clock::now`; the test advances by `TIMEOUT` after the fake `gh` start marker, and asserts the logical time moved. Check 3.
- `crates/adlc-core/src/engine.rs`, `doctor.rs`, `completion.rs`: each limit reads one function. With the `fixture-tables` feature, that function reads `ADLC_NEXT_TEST_LIMITS`; without it, the function returns the constant. Check 4.
- Fake scripts in the changed tests: `sleep N` becomes a ready file plus a wait for a release file. Check 6.
- `docs/testing.md`, `docs/contract.md`: describe the lint check and the test-build limit setting. No check: docs.

### Implementation choices

- Copy the `AdvanceAfter` pattern into each crate's test support. Do not move it to a shared crate.
- Before the lint step is final, plant one direct read in a library target and confirm the step fails.
- Measure CI times from the `junit.xml` of the base commit's main run and of the pull request's run.

### Test plan

- Unchanged: the shared clock's own tests cover the manual and the real clock.
  - `crates/adlc-base/src/clock.rs`
- Unchanged: the four tests already start their budget at the command marker.
  - `crates/adlc-packs/tests/it/steps.rs`
  - `crates/adlc-packs/tests/it/base_proof.rs`
- Unchanged: these tests name their own `TIMEOUT`, `SETTLE`, `testing` or `Cargo` items, the Rust pack's clippy static check, or the clock functions and `AdvanceAfter` that this plan reads without changing. The lint check covers library and binary targets only, so test code may still read the system clock.
  - `adapters/claude-code/test/hook.test.mjs`
  - `conformance/packs/go/module/ledger/ledger_test.go`
  - `conformance/packs/go/module/unrelated/unrelated_test.go`
  - `crates/adlc-evidence/tests/it/chain.rs`
  - `crates/adlc-evidence/tests/it/evidence.rs`
  - `crates/adlc-evidence/tests/it/isolation.rs`
  - `crates/adlc-evidence/tests/it/sign.rs`
  - `crates/adlc-gate/tests/it/gate.rs`
  - `crates/adlc-mutator/tests/it/run_loop.rs`
  - `crates/adlc-next/tests/cli/adapter_ops.rs`
  - `crates/adlc-next/tests/lifecycle/dispatch_in_flight.rs`
  - `crates/adlc-next/tests/lifecycle/legacy_relation_budget.rs`
  - `crates/adlc-next/tests/lifecycle/serve.rs`
  - `crates/adlc-next/tests/lifecycle/stop.rs`
  - `crates/adlc-next/tests/passes_gate/run_passes_gate.rs`
  - `crates/adlc-next/tests/planning/start_request_relation.rs`
  - `crates/adlc-next/tests/review/verify.rs`
  - `crates/adlc-next/tests/support/existing_steps.rs`
  - `crates/adlc-next/tests/support/mod.rs`
  - `crates/adlc-packs/tests/it/command.rs`
  - `crates/adlc-packs/tests/it/process_groups.rs`
  - `crates/adlc-packs/tests/support/advance.rs`
  - `crates/adlc-packs/tests/support/mod.rs`
  - `crates/adlc-packs/tests/support/mutation_switched_steps.rs`
  - `crates/adlc-paths/tests/it/unlisted_programs.rs`
  - `crates/adlc-review/tests/it/external_packs.rs`
  - `crates/adlc-review/tests/it/pack_policy.rs`
  - `crates/adlc-review/tests/it/team_rules.rs`

### Checks

Check 1: `cargo clippy --locked --workspace --lib --bins -- -D warnings -D clippy::disallowed_methods`
Check 2: `cargo nextest run -p adlc-signals stat_cache_skips_settled_files_and_never_hides_a_rewrite`
Check 3: `cargo nextest run -p adlc-core public_lookup_uses_the_three_second_timeout`
Check 4: `cargo nextest run -p adlc-next -E 'test(opencode_start_kills_stuck_discovery_and_leaves_no_run) or test(doctor_names_missing_gh_a_gh_without_login_and_a_stalled_gh) or test(doctor_tells_a_slow_zsh_from_a_missing_zsh)'`
Check 5: `cargo nextest run -p adlc-packs -E 'test(test_first_refuses_a_step_level_timeout) or test(test_first_refuses_an_exhausted_format_budget_without_freezing) or test(mutation_with_no_mutants_runs_no_test_command) or test(base_tree_stays_in_the_kept_folder_after_success_refusal_timeout_and_signal)'`
Check 6: pull-request: lists each kept real test, and each deleted duplicate with the test that still covers it
Check 7: pull-request: lists each converted test and the behaviour assertions that it keeps
Check 8: pull-request: lists each converted test's CI time before and after the change
