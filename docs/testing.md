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

The core runs the commands in `.adlc/config.json` itself and puts the result in the run
record.

## Time limits in tests

Product code reads time through [clock.rs](../crates/adlc-base/src/clock.rs). Production uses the system clock.
A test installs a `clock::Manual` clock and moves it forward. A helper thread advances the clock after a command
writes its start marker. This starts a budget at its command, so setup time cannot spend it.

A command that waits writes a ready file and waits for a release file. It does not sleep for a time limit.
Keep one real test for each process mechanism, such as a killed process group, a detached child, a core kill and a
slot. These tests finish in about 100-300 ms.

## Where tests live

| Test kind | Where |
| --- | --- |
| Unit tests | Beside the code, in a `#[cfg(test)]` module. |
| Integration tests for the `adlc-next` binary | [crates/adlc-next/tests/it/](../crates/adlc-next/tests/it/). Add the module to [main.rs](../crates/adlc-next/tests/it/main.rs). |
| CLI tests | [crates/adlc-next/tests/cli/](../crates/adlc-next/tests/cli/). |
| Shared helpers for the `adlc-next` tests | [crates/adlc-next/tests/support/mod.rs](../crates/adlc-next/tests/support/mod.rs). |
| Conformance vectors and tests | [conformance/vectors/](../conformance/vectors/) and [crates/adlc-conformance/tests/](../crates/adlc-conformance/tests/). |

The dashboard tests use one module for each view:

- [dashboard.rs](../crates/adlc-next/tests/it/dashboard.rs) holds the dashboard data and repository tests.
- [dashboard_render.rs](../crates/adlc-next/tests/it/dashboard_render.rs) holds the terminal render tests.
- [dashboard_live.rs](../crates/adlc-next/tests/it/dashboard_live.rs) holds the terminal live-view tests.

## Split test files

Add a new case as a row in an existing table-driven test or a new function in an existing
module when it fits.
When a new test file holds several separate behaviour groups, make it a module folder under
the existing test target, with one file for each group.
Do not add a top-level integration-test file for each group: each one becomes another
compiled test binary.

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
  outside the checkout. The core's trusted lookup skips a tool inside a checkout.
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
