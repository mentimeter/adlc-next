# Skip the mutation baseline without mutants and pause runaway mutation runs

## Intent
Mutation stops wasting machine time on changes with nothing to test, and asks the owner before a run that would take hours ([issue](https://github.com/mentimeter/adlc-next/issues/1730)).

- A one-line JSON change with no mutants still ran the full test suite for 22 seconds.
- A run with 87 mutants and a 153-second test suite ground on for 44 minutes and estimated 4.7 hours.
- The core told the agent to keep calling done, and the owner was never asked.

Scope: the zero-mutant skip and the pause before long runs; open follow-up issues for the wrapper config and TypeScript fail-fast.

## Done when
1. A change that makes no mutants passes mutation without running the test command.
2. A fresh mutation run whose estimated time is over the limit stops before its first mutant and keeps its baseline time for the next call.
3. The owner gets a question to retry or stop; the pause adds no try, and after retry the mutants run without a second pause.
4. A repository can set the limit in its config, and the core refuses a value outside the allowed range.

## Behavior choices
- With no mutants, mutation still reports skipped files, unmatched lines and the "no mutants on changed lines" question as today.
- The pause fires over two step time limits, about 50 minutes by default; `mutation.runawayMinutes` in `.adlc/config.json` can change it. The value 0 asks before every fresh run.
- The estimate counts each pending mutant at the baseline time of the test command that will run it.
- The pause happens once per set of inputs. A new commit, a new test command or a new binary starts a fresh run, which can pause again.
- To narrow the tests, the owner edits the test config and answers retry. The new test command starts a fresh run with a new estimate.

## Out of scope
- A config for wrapper test scripts. Its follow-up issue uses `mutation.testCommand` in `.adlc/config.json`, such as `pnpm exec vitest run`, with an optional `test.runner` hint.
- A failed-test line for the TypeScript pack. Keep the TypeScript pack without a failed-test line; the wrapper config already gives vitest and jest their stop-at-first-failure option.
- The one-off mutation reply that conformance vectors use keeps its baseline rules.
- Skipping mutation with a recorded caveat as a third answer.

## Changed tests
- `crates/adlc-packs/tests/support/mutation_step_packs.rs`: `mutation_runs_the_scope_build_passed_and_new_tests_outside_fall_back` proved the fallback command through a failing baseline on a change with no mutants. That baseline no longer runs, so the test checks the saved `testCommand` names the fallback command instead.

---

## Appendix

### Links
- `https://github.com/mentimeter/adlc-next/commit/ac860781c6e2dc730933e757076cdd8fdf797df6`: read; the version the issue observed. The plan reads the same code at the run base `a9c4c1f`.
- `https://github.com/mentimeter/adlc-next/blob/ac860781c6e2dc730933e757076cdd8fdf797df6/packs/typescript/pack.json#L20-L68`: read at the run base; relevant only to the follow-up wrapper config.
- `https://github.com/mentimeter/adlc-next/blob/ac860781c6e2dc730933e757076cdd8fdf797df6/crates/adlc-packs/src/mutation/related.rs#L657-L719`: out of scope; runner suffix matching belongs to the wrapper config follow-up.
- `https://github.com/mentimeter/adlc-next/blob/ac860781c6e2dc730933e757076cdd8fdf797df6/crates/adlc-packs/src/mutation.rs#L568-L657`: read at the run base; `stop_at` and `classify`, unchanged here.
- `https://github.com/mentimeter/adlc-next/blob/ac860781c6e2dc730933e757076cdd8fdf797df6/packs/typescript/pack.json`: read at the run base; no `mutation.stopAt`, pinned by `mutation_switched_contract.rs`.
- `https://github.com/mentimeter/adlc-next/blob/ac860781c6e2dc730933e757076cdd8fdf797df6/crates/adlc-packs/src/mutation.rs#L1945`: read at the run base; `pending_result` only reports after a full budget.
- `https://github.com/mentimeter/adlc-next/blob/ac860781c6e2dc730933e757076cdd8fdf797df6/crates/adlc-packs/src/mutation.rs#L878-L896`: read at the run base; `switched_decides_all(None, &[])` is false.
- `https://github.com/mentimeter/adlc-next/blob/ac860781c6e2dc730933e757076cdd8fdf797df6/crates/adlc-packs/src/mutation.rs#L2957-L2966`: read at the run base; the classic baseline in the step runner.

### Changes
- `crates/adlc-packs/src/mutation.rs`, step runner:
  - Move the "no pack has a switch form" classic baseline (`None => Some(run_classic(..))` near the start of the uncached branch) after mutant generation, and run it only when `generated.mutants` is not empty.
  - Skip the post-stage `run_classic` when `generated.mutants.is_empty()`. Keep `switched_decides_all` as it is.
  - The saved result keeps `"baselineMs": null`, `skipped`, `unmatched` and `noMutants`.
- `crates/adlc-packs/src/mutation.rs`, runaway pause: on a fresh key (`!reuse`) with pending mutants, after the classic baseline block and its save, compute the projection. Each pending mutant counts the baseline of its related command when it has one, else `baselineMs`, else `switchedBaselineMs`. When the projection is over the limit, save the result, note cause `mutation-runaway` with `crate::trace::cause`, and refuse `not-ready`. The message names the pending count, the projection in minutes, the limit, and `relatedUnavailable` when set. A resumed call (`reuse`) never pauses.
- `crates/adlc-packs/src/config.rs`: read `mutation.runawayMinutes` from the config at the run base, as `mutation.workers` is read. Whole number from 0 to 1440. Absent means two step budgets. The error names the range and the default.
- `crates/adlc-core/src/engine.rs` (`flail`) and `crates/adlc-core/src/engine/done.rs`: treat `mutation` with cause `mutation-runaway` like `build` with `test-command-timed-out`. Open `handover-mutation` at once with `retry` and `stop`, add no try, and skip `child_wait`. The owner text says retry continues the saved run.
- `crates/adlc-core/src/timing.rs`: add the cause to the list in the comment.
- `docs/contract.md`: in "Mutation: the per-mutant limit and the cache", the classic baseline runs only when the change has at least one mutant. Add "Mutation: runaway pause" after "Mutation: progress and tries".
- `docs/configuration.md`: add a `mutation.runawayMinutes` row beside `mutation.workers`.

### Implementation choices
- The pause reuses the handover that a timed-out `build` opens, so the owner sees the same `retry` and `stop` choices.
- The pause fires only on a fresh cache key. The saved result keeps the baseline, so retry resumes without a second baseline or a second pause. No new run state is needed.
- The limit is configurable, so integration tests set 0 instead of needing a slow suite.
- The default limit reads the configured step budget through `crate::steps::step_budget`, never the call's deadline. So the short test budgets that `set_budget_from_first_test_command` sets do not trip the pause.
- The pause reuses the question id `handover-mutation`. The handover after the try limit keeps its text and options.

### Test plan
- Test: `crates/adlc-packs/tests/support/mutation_step_packs.rs`, new `mutation_with_no_mutants_runs_no_test_command`. Table rows: the plain pack without a switch form, and the Rust pack with a change that holds no mutant. Each uses a test command that fails if it runs, and expects `Verdict::Pass` with `baselineMs` null and `noMutants` kept.
- Test: `crates/adlc-packs/tests/support/mutation_step_packs.rs`, new `mutation_pauses_before_the_first_mutant_when_the_estimate_is_too_long`. Rows: limit 0 refuses with cause `mutation-runaway`, all mutants `pending`, `baselineMs` saved; the next call resumes and decides mutants without the cause. The default limit does not pause.
- Test: `crates/adlc-packs/tests/it/config.rs`, new `mutation_runaway_minutes_come_from_the_config_at_the_run_base`. Rows: absent, 0, 30, 1440, 1441, -1, a string.
- Test: `crates/adlc-core/tests/it/mutation_step.rs`, new `a_mutation_run_over_the_runaway_limit_asks_the_owner_without_a_try`. Base config sets `mutation.runawayMinutes` to 0. Expect `handover-mutation` with `retry` and `stop`, waiting for owner, no try; after `retry`, done decides mutants.
- Unchanged: `crates/adlc-core/tests/it/mutation_step.rs`: `changed_code_without_mutants_asks_before_mutation_continues_as_not_run` pins the kept no-mutants question.
- Unchanged: `crates/adlc-packs/src/mutation/switched_tests.rs`: `switched_decides_all` keeps its rules.
- Unchanged: `crates/adlc-conformance/tests/it/mutation_switched_contract.rs`, `crates/adlc-conformance/tests/it/main.rs`: the TypeScript pack keeps no `stopAt`, and the switched contract does not change.
- Unchanged: `crates/adlc-conformance/tests/it/mutation_related_contract.rs`, `crates/adlc-packs/tests/it/manifest.rs`: `stopAt` and its manifest rules do not change.
- Unchanged: `crates/adlc-core/src/claude_code/tests.rs`, `crates/adlc-core/tests/it/planning.rs`: their `stop_at` words name other limits, not the mutation failed-test line.
- Unchanged: `crates/adlc-core/tests/it/commit_plan_files.rs`, `crates/adlc-core/tests/it/dashboard.rs`, `crates/adlc-core/tests/it/lifecycle.rs`, `crates/adlc-core/tests/it/run_passes_gate.rs`: they read run timing; the plan only adds a cause to a comment in `timing.rs`.
- Unchanged: `crates/adlc-core/tests/it/dispatch_wait.rs`: `child_wait` keeps its rules; only the runaway cause at `mutation` skips it.
- Unchanged: `crates/adlc-core/tests/it/test_first_out_of_scope.rs`: the `handover-mutation` question after the try limit keeps its text, its options and its try count.
- Unchanged: `crates/adlc-mutator/tests/it/run_loop.rs`: the mutant loop and its `baselineMs` limits do not change.
- Unchanged: `crates/adlc-packs/tests/it/mutation_related.rs`, `crates/adlc-packs/tests/support/mutation_related_unit.rs`, `crates/adlc-packs/tests/support/mutation_switched_steps.rs`: each change holds mutants, so the classic baseline rules hold; their baselines are far under the default limit, so no pause.
- Unchanged: `crates/adlc-packs/tests/it/mutation_saved_baselines.rs`: the one-off reply keeps its baseline rules.
- Unchanged: `crates/adlc-packs/tests/it/config.rs`, `crates/adlc-packs/tests/it/steps.rs`: the plan only reads the step budget; its default, its limits and how commands share it do not change.
- Unchanged: `crates/adlc-packs/tests/it/mutation_coverage.rs`, `crates/adlc-packs/tests/it/mutation_pack.rs`, `crates/adlc-packs/tests/it/mutation_switched.rs`, `crates/adlc-packs/tests/it/mutation_switched_typescript.rs`, `crates/adlc-packs/tests/it/typescript_mutation.rs`: they pass `testCommand` to the one-off mutation reply, whose baseline rules do not change; the plan adds no `mutation.testCommand` config.
- Unchanged: `crates/adlc-conformance/tests/it/rust_test_repo.rs`: its vector `testCommand` runs a fixture repository's tests, outside the mutation step.
- Unchanged: `crates/adlc-conformance/tests/it/model_fallback.rs`: its `step_budget` names the model-call review budget, which the plan does not touch.

### Checks
Check 1: `cargo test --offline -p adlc-packs mutation_with_no_mutants_runs_no_test_command`
Check 2: `cargo test --offline -p adlc-packs mutation_pauses_before_the_first_mutant_when_the_estimate_is_too_long`
Check 3: `cargo test --offline -p adlc-core --test it a_mutation_run_over_the_runaway_limit_asks_the_owner_without_a_try`
Check 4: `cargo test --offline -p adlc-packs --test it mutation_runaway_minutes_come_from_the_config_at_the_run_base`
