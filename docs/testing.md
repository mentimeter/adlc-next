# Testing

This page maps the test files and the shared test helpers.
See [writing tests](../CONTRIBUTING.md#writing-tests) for the rules that decide what to test.

## Run tests

Use `nextest` with a filter for the test you change.
Do not run the full test suite locally.

```bash
cargo nextest run -p adlc-next dashboard_web::
cargo nextest run -p adlc-next dashboard::personal_list_skips_temporary_folders
cargo fmt -p adlc-next
cargo clippy -p adlc-next --tests -- -D warnings
```

ADLC runs the commands in `.adlc/config.json` itself and puts the result in the run
record.

## Time limits in tests

Product code reads time through [clock.rs](../crates/adlc-base/src/clock.rs). Production uses the system clock.
A test installs a `clock::Manual` clock and moves it forward. A helper thread advances the clock after a command
writes its start marker. This starts a budget at its command, so setup time cannot spend it.

CI refuses `Instant::now`, `Instant::elapsed`, `SystemTime::now` and `SystemTime::elapsed` in library and binary
targets through [clippy.toml](../clippy.toml). A kept direct read carries
`#[expect(clippy::disallowed_methods, reason = "...")]` with its reason. Test code may still read the system clock.

A test that starts ADLC as a separate process cannot install a manual clock. A test build reads
`ADLC_NEXT_TEST_LIMITS` for the Git start check (`git-start`), the doctor probes (`github-token`, `github-read`,
`version`), the zsh check (`zsh`), the `__complete` budget (`complete`), the session title budget
(`session-title`) and the `done` liveness probe and responder (`liveness-probe`, `liveness-start`, `liveness-stop`).
The value is a comma-separated list of `name=milliseconds` entries. A release build has no code that reads it.

A test that checks an answer sets a limit that no answer reaches, or installs a manual clock in process. A test that
checks a late answer sets the limit to `0`. No test judges whether a real answer arrives in time, because a busy
machine decides that.

A curl request has a real time limit that a manual clock cannot stop. A test that calls the dashboard's OpenCode
requests in its own process installs `opencode::Limits` with a limit that no answer of its fake server reaches. A
check of a request that gets no answer installs a short limit for that request only.

A command that waits writes a ready file and waits for a release file. It does not sleep for a time limit.
Keep one real test for each process mechanism, such as a killed process group, a detached child, a core kill and a
slot. These tests finish in about 100-300 ms.

## Where tests live

| Test kind | Where |
| --- | --- |
| Unit tests | Beside the code, in a `#[cfg(test)]` module. |
| Integration tests for the `adlc-next` binary | The target folders under [crates/adlc-next/tests/](../crates/adlc-next/tests/). Add the module to that target's `main.rs`. |
| CLI tests | [crates/adlc-next/tests/cli/](../crates/adlc-next/tests/cli/). |
| Shared helpers for the `adlc-next` tests | [crates/adlc-next/tests/support/mod.rs](../crates/adlc-next/tests/support/mod.rs). A target's `main.rs` loads a helper with `#[path]` only when one of its modules uses it. |
| Conformance vectors and tests | [conformance/vectors/](../conformance/vectors/) and [crates/adlc-conformance/tests/](../crates/adlc-conformance/tests/). |

The dashboard tests use one module for each view:

- [dashboard.rs](../crates/adlc-next/tests/dashboard/dashboard.rs) holds the dashboard data and repository tests.
- [dashboard_render.rs](../crates/adlc-next/tests/dashboard/dashboard_render.rs) holds the terminal render tests.
- [dashboard_live.rs](../crates/adlc-next/tests/dashboard/dashboard_live.rs) holds the terminal live-view tests.

## Test targets

The `adlc-next` integration tests build as nine test targets. A target holds modules that use the same narrow helpers, and slow modules do not share a target. Each target is a folder under [crates/adlc-next/tests/](../crates/adlc-next/tests/) with a `main.rs` that declares its modules.

| Target | Modules |
| --- | --- |
| `passes_gate` | `run_passes_gate` |
| `signals` | `signals`, `signals_adapter`, `signals_harness_judge` |
| `retroactive` | `retroactive`, `retroactive_regressions`, `retroactive_setup`, `retroactive_steps`, `retroactive_text`, `retroactive_vectors` |
| `planning` | `planning`, `plan_review`, `plan_hygiene`, `plan_hygiene_locked`, `plan_hygiene_stages`, `plan_invalid_config`, `premortem`, `commit_plan_files`, `owner_wait_vectors`, `eval`, `eval_handover_stop_vectors`, `eval_stop_reply_vectors`, `settle_question_vectors`, `settings_isolation`, `start_context`, `start_request_relation`, `start_cleanup`, `request_concerns_fixture`, `related_handoff`, `run_hygiene_vectors`, `manual_checks` |
| `owner` | `owner_confirmation`, `owner_confirmation_click`, `owner_confirm_guard`, `human_gates`, `remote_decision`, `remote_run`, `route_pin`, `approval_signing`, `relay_approval_log` |
| `review` | `review`, `review_listed_commands`, `review_statements`, `second_opinion`, `verify`, `certificate` |
| `build` | `build_steps`, `mutation_step`, `test_command`, `test_first_out_of_scope`, `test_first_packs`, `kept_build_vectors`, `tool_before`, `publication`, `pull_request_step`, `rebase`, `merged_branch`, `run_branch_push`, `commit_subjects` |
| `dashboard` | `dashboard`, `dashboard_live`, `dashboard_render`, `dashboard_web`, `report`, `runs`, `run_usage`, `run_usage_extra`, `run_stats_vectors`, `record_stats`, `run_record_vectors`, `learn`, `learn_ci`, `learn_export`, `learn_propose`, `learn_retire`, `session_learnings`, `measure_verb` |
| `lifecycle` | `lifecycle`, `full_lifecycle`, `javascript_lifecycle`, `typescript_lifecycle`, `step_walk`, `step_table_upgrade`, `step_table_vectors`, `worktree`, `serve`, `serve_native_question`, `harness_owned_base`, `no_checkout`, `adoption_lock`, `run_settings`, `run_conditions`, `run_writer`, `team_rules`, `legacy_relation_budget`, `evidence_identity`, `dispatch_fallback`, `dispatch_in_flight`, `dispatch_model_base`, `dispatch_vectors`, `dispatch_wait`, `restart_stopped_run`, `stop`, `resume` |

A target's `main.rs` holds only comments, `mod <name>;` lines and `#[path = …]` lines. A module file lives beside its target's `main.rs`, so its test names keep the form `<module>::<test>`.

## Split test files

Add a new case as a row in an existing table-driven test or a new function in an existing
module when it fits.
When a new test file holds several separate behaviour groups, make it a module folder under
the existing test target, with one file for each group.
Do not add a top-level integration-test file for each group: each one becomes another
compiled test binary.

Put a new test module in the target whose existing modules it belongs with. Add its file beside that target's `main.rs` and one `mod <name>;` line to that `main.rs`. Do not add a new target unless no existing target fits. Add a `#[path]` helper line to a target's `main.rs` only when one of its modules uses that helper.

## Scratch folders

A [`Scratch`](../crates/adlc-conformance/src/fixture.rs) is a temporary folder that removes
itself on drop.

- Use [`Scratch::new`](../crates/adlc-conformance/src/fixture.rs),
  [`Scratch::under`](../crates/adlc-conformance/src/fixture.rs) or
  [`Scratch::temp`](../crates/adlc-conformance/src/fixture.rs) in
  [fixture.rs](../crates/adlc-conformance/src/fixture.rs).
- Use the [`target_scratch!`](../crates/adlc-conformance/src/fixture.rs) macro in an
  integration test. It places the folder under `CARGO_TARGET_TMPDIR` and always writes a Cargo
  fence there.
- Use [`scratch_repo`](../crates/adlc-next/tests/support/mod.rs) for a new Git repository in a
  scratch folder.
- Set `ADLC_KEEP_SCRATCH=1` to keep a scratch folder after a test.

`Scratch` has a public `path: PathBuf` field, a
[`path()`](../crates/adlc-conformance/src/fixture.rs) method and implements
`Deref<Target = Path>`, `AsRef<Path>` and `AsRef<OsStr>`.
Borrow the path with `scratch.path()`, `&scratch.path` or `&*scratch`. Do not move
`scratch.path` out of the value: `Scratch` implements `Drop`.

## Start the binary or a child process

Use [`support::command`](../crates/adlc-next/tests/support/mod.rs) for the `adlc-next` binary.
It uses [`support::BIN`](../crates/adlc-next/tests/support/mod.rs), removes provider and session
variables, isolates Git config and stops repository registration by default.
Set test overrides on the returned `Command` after this call.

For another program, use
[`adlc_conformance::core::isolated_command`](../crates/adlc-conformance/src/core.rs) in
[core.rs](../crates/adlc-conformance/src/core.rs).
Use [`clean_command`](../crates/adlc-conformance/src/core.rs) when the child starts another
core or the OpenCode driver, because that program gives its whole environment to its own
children.

## Fake tools and Git

- Write a fake program with
  [`support::write_executable`](../crates/adlc-next/tests/support/mod.rs).
- Put fake trusted tools in [`support::tool_dir`](../crates/adlc-next/tests/support/mod.rs),
  outside the checkout. ADLC's trusted lookup skips a tool inside a checkout.
- Use [`support::write_opencode_stand_in`](../crates/adlc-next/tests/support/mod.rs) or
  [`support::opencode_beside_binary`](../crates/adlc-next/tests/support/mod.rs) for a stand-in
  OpenCode.
- Use [`support::git`](../crates/adlc-next/tests/support/mod.rs) or
  [`adlc_conformance::test_env::git`](../crates/adlc-conformance/src/test_env.rs) for Git
  commands with isolated configuration.

## Skip a test

Use [`adlc_conformance::test_env::skip`](../crates/adlc-conformance/src/test_env.rs) or one of
its helpers, such as
[`skip_without_program`](../crates/adlc-conformance/src/test_env.rs) or
[`skip_without_node`](../crates/adlc-conformance/src/test_env.rs), when a test needs a tool
that the computer may lack.
A skip becomes a failure in CI or when `ADLC_TEST_REQUIRE_ALL=1` is set.

## Make a small change compile first

Add a small test or module stub and compile it before you write a large test file.
Use the edit tool for changes in test code. Do not use a broad `sed -i` replacement across a
test file: it can change a second matching line and add a new error.
