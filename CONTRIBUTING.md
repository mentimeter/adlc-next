# Contributing

This project is maintainer-led. Issues are open to everyone. Only collaborators can open pull requests.

A collaborator is a person with the write, maintain or admin role in this repository. If you are not a collaborator,
contribute through an issue:

- Report a bug. See [report a bug](#report-a-bug).
- Propose an idea. See [propose a feature](#propose-a-feature).

A maintainer reads each issue and decides on the next step.

## Report a bug

Use the [bug report form](.github/ISSUE_TEMPLATE/bug_report.yml). Say what happened, what you expected and how to
reproduce it. The form adds the `needs-triage` label. A maintainer triages the report first and then
replaces that label with `bug`.

## Report a security problem

Do not open a public issue. Follow [SECURITY.md](SECURITY.md) to report it privately.

## Propose a feature

Use the [feature request form](.github/ISSUE_TEMPLATE/feature_request.yml). Describe the problem and the outcome you
want. A maintainer marks the issue `accepted` when the project takes on the work.

## Open a pull request

This section is for collaborators. Every pull request needs a linked issue:

- A bug fix links a bug report with the `bug` label. Write `Fixes #N` in the description, where `N` is the issue
  number.
- Anything else links an issue that a maintainer marked `accepted`.

The [intake workflow](.github/workflows/pr-intake.yml) closes other pull requests automatically. They reopen on their
own once they link a bug report or an accepted issue. Comment `/recheck-intake` on a pull request to check it
again.

## Rules for every pull request

- **One change per pull request.** Start from an issue with a short plan and its done-when checks.
- **The owner merges.** Do not merge a pull request yourself.
- **Workflow changes need a code owner.** A change under [.github/](.github/) needs a review from the team in
  [CODEOWNERS](.github/CODEOWNERS).
- **Never weaken a test, a check or a vector to make a build pass.** If a check is wrong, say so in the pull request
  and leave it failing.
- **A contract change comes with its vector or behaviour test,** in the same pull request.
- **Readers ship before writers.** A release that reads a new field ships before any change writes that field.
  When a gate meets data from a newer adlc-next, it reports `newer-writer` and never counts the step as checked.
  `gate.newerWriter: warn` (the default) warns; `fail` fails. Set `fail` to enforce this rule.
- **Tests check behaviour, not words.** See [writing tests](#writing-tests).
- **While `main` is red, stop merging unrelated changes.** See [a red main](#a-red-main).
- **Write as if the repository were public,** including commit messages, issues and pull requests:
  - no names of internal repositories, people, channels, tickets or customers;
  - no credentials, tokens or keys of any kind, and no credential-shaped test strings in committed files; build such
    strings at run time in tests;
  - synthetic test data only.

### Writing tests

For test files, shared fixtures and test commands, see [testing](docs/testing.md).

nextest runs each test in its own process. A test costs its setup every time, so add as few as the change needs.

- A test checks a result: a decision, a refusal code, a file or a field. It never checks the words of a document or
  that another test exists.
- A new case for an existing function is a new vector line or a new row in a table-driven test, not a new `#[test]`.
  Each row has a name that the failure message shows.
- A fix adds one regression test or one row for the bug.
- Checks that need the same slow setup share one test. A `OnceLock` does not share a result between tests, because
  each test runs in a new process.
- Tests that need the same slow fixture copy one template.
  [`template::prepared`](crates/adlc-evidence/tests/support/template.rs) builds it once for each test binary.
  - Each CI shard has its own disk, so it builds the template again. To build it once, add the tests to `TOGETHER`
    in [shard-plan.ts](.github/scripts/shard-plan.ts).
  - Tests that start at the same time wait for the same build. A test group with one thread in
    [nextest.toml](.config/nextest.toml) runs its tests one at a time, so only the first one waits. Keep such a group
    short: its tests run one after another in one shard.
  - [`template::relocate`](crates/adlc-evidence/tests/support/template.rs) rewrites the old folder name in the text
    files of a copied run, such as its git config.
- Check the wording of a message in one test. Other tests check its code.

### Pull request titles

Write each pull request title in the [Conventional Commits](https://www.conventionalcommits.org) form
`type(scope): summary`. For example: `fix(gate): refuse a stale patch id`.

| Part | Rule |
| --- | --- |
| `type` | Use the type that tells what the change does. See the type table. |
| `scope` | Use the main area of the change, without the `adlc-` prefix. If no single area fits, leave out the scope. |
| `summary` | Use lowercase after the colon. Use the imperative mood. Do not end with a period. |

| Type | Use it for |
| --- | --- |
| `feat` | A new capability. |
| `fix` | A fix to behavior. |
| `docs` | Documentation only. |
| `test` | Tests only. |
| `refactor` | A code change that keeps the behavior. |
| `perf` | A change that makes the tool faster. |
| `ci` | CI workflows. |
| `build` | Dependencies and the toolchain. |
| `chore` | Other maintenance. |

The scope is one of: `core`, `gate`, `evidence`, `lint`, `review`, `paths`, `signals`, `models`, `mutator`, `packs`,
`ticket`, `conformance`, `contract`, `cli`, `ci` or `docs`.

## Local build cache

[sccache](https://github.com/mozilla/sccache) is an optional compiler wrapper that caches compiled crates between
local builds. This repository does not turn it on for you, and CI does not use it. To use it, install it and set
`RUSTC_WRAPPER=sccache` on your local commands:

```sh
RUSTC_WRAPPER=sccache cargo nextest run -p adlc-signals
```

Do not set `RUSTC_WRAPPER` in [`.cargo/config.toml`](.cargo/config.toml). Contributors without sccache cannot build.

## What CI runs

[CI](.github/workflows/ci.yml) runs only the jobs that a pull request needs.
[ci-changes.ts](.github/scripts/ci-changes.ts) decides from the changed paths.

- A pull request skips the Rust jobs when it changes only Markdown files under `docs/`, Markdown files at the root,
  files under `apps/`, or run data under `.adlc/changes/` other than a `spec.md`. A path that a Rust file under
  `crates/` names still runs them.
- A pull request runs only the Rust tests that its changes can affect:
  - A change to a crate's library runs every test of that crate and of each crate that depends on it. A crate that
    lists it only as a dev dependency runs its tests too, but the crates that depend on that crate do not. A dev
    dependency builds only into the tests of the crate that lists it.
  - With a coverage map, a change to a library file runs only the tests whose code ran that file. The nightly
    [coverage map](.github/workflows/coverage-map.yml) job runs every test once with coverage and saves, for each
    library file under `crates/<crate>/src/`, the tests that ran it. The map applies only when its commit is an
    ancestor of the pull request's base and at most 7 days older than it (`MAX_MAP_AGE_DAYS`). Files that `main`
    added after the map do not stop it, so a test that reaches a changed file only through such a file can be left out.
    A push to `main` runs it. Without such a map, the other rules here apply. They also apply to a file with no row,
    a file of a procedural macro crate, a file that defines a `macro_rules!` macro, and a file that `include!`,
    `include_str!` or `include_bytes!` reads: coverage does not see code that runs only at compile time. A crate's `Cargo.toml` or `build.rs` is no library file.
  - A change to one module of the [conformance library](crates/adlc-conformance/src/lib.rs) runs only the tests of
    the files that use that module, or a module that uses it. A change to its `src/lib.rs`, its `build.rs` or a file
    outside its modules runs every test of each crate that uses the library.
  - While `adlc-conformance` is the only crate that depends on the [schema library](crates/adlc-schema/src/lib.rs)
    normally, a change to a conformance vector that the schema library names only in its `SPECS` registry
    (`file: "<name>"`) runs the tests of `adlc-schema` and `adlc-conformance` and the test modules that name the
    vector. A match anywhere else in the schema library, such as `include_str!`, still changes the schema library. If
    another crate depends on the schema library normally, a vector change follows the library rule above.
  - A change to test code, or to a file that only test code names, runs those tests: one test module when the file is
    a standalone module of an integration test target, else the whole target or crate. The tests of each file that
    includes such a file with `#[path]` or `include!`, directly or through another included file, run too. When the
    script cannot tell which file a `#[path]` names, such as one inside an inline module, the including crate runs
    every test.
  - A change to a `spec.md` under `.adlc/changes/` runs only the `spec` tests of
    [adlc-ticket](crates/adlc-ticket/tests/it/spec.rs), which check every committed spec. `READERS` in
    [ci-changes.ts](.github/scripts/ci-changes.ts) lists such files that a test reads through a path that it builds.
  - A change to a file outside `crates/` that a script reads also runs the tests that a change to that script runs,
    whether a crate names the file or not. An example is a test helper that a Node test imports. A JavaScript or
    TypeScript file reads a file when it names it by a relative path, with or without its extension, or when it builds
    the path in a folder that it lists or from a name that it holds. A data file, such as a config, reads a script
    that it names by its full path. Markdown files and workflows read nothing.
  - A path that no crate owns or names, and that no script names, such as `Cargo.lock`, the toolchain or the nextest
    config, runs every test. A path that such a file reads runs every test too.
  - The build job builds only those crates and uses fewer shards for fewer tests. The run's summary names the
    selection.
- A push to `main`, a merge queue run and a manual run always run every job and every test. So `main` still catches a
  failure in a test that a pull request did not run.
- The `site` job builds the [website](apps/site/README.md) when a pull request changes a path that the site reads:
  `apps/`, `docs/`, the pnpm workspace files, lint rule data or a schema. It is not a required check.
- The required checks are `rust (ubuntu-latest)` and `secret-scan`. They run on every event and always report. When
  the Rust jobs skip, `rust (ubuntu-latest)` passes and says why.
- [CodeQL](.github/workflows/codeql.yml) scans every language on `main`, the weekly schedule and a manual run, and
  leaves Rust out on a pull request. On `main`, it opens one issue for each open alert.
- A release fails while an open CodeQL alert remains on `main`. Fix or dismiss the alert first.
- Some tests need `ssh-keygen`, some need file permissions that hold, and some need a newer git. Root (uid 0)
  ignores file permissions. Without these, such a test skips and prints why. CI sets
  `ADLC_TEST_REQUIRE_SSH_KEYGEN=1`, `ADLC_TEST_REQUIRE_PERMISSIONS=1` and `ADLC_TEST_REQUIRE_GIT_FEATURES=1`, so
  there a skip is a failure. See
  [test_env.rs](crates/adlc-conformance/src/test_env.rs).
- A test that needs another program, such as `node` or `script`, skips with `test_env::skip`. Do not write your
  own `return`. The skip fails when `CI` or `ADLC_TEST_REQUIRE_ALL=1` is set.
- A wall-clock assertion checks that an event happened, such as a kill or a cut-off stall. Make the bound
  generous, well above the expected time, and well below the time of the failure it catches.
- A test starts git through `test_env::git()` in [test_env.rs](crates/adlc-conformance/src/test_env.rs). It keeps the
  global and system git config and inherited `GIT_*` variables out of the test. The `scripts` job runs
  [test-git-starts.ts](.github/scripts/test-git-starts.ts), which rejects `Command::new("git")` in test code, in any
  spelling, and a shell that runs git. It also rejects a test start of a program that is not a string literal,
  unless the program is the test binary, a cargo-built binary, or an entry in its `PROGRAM_ALLOWED` list.
- A core test builds its fixture repository with `crate::testutil::git` in
  [testutil.rs](crates/adlc/src/testutil.rs), not with the product helper `crate::git::git`. The product helper
  runs git with the person's config. The same script rejects the product helper and its siblings `git_input`,
  `git_read` and `git_read_raw` in test code, also through `use super::*` from a parent that imports them.
- A unit test in another crate builds its fixture with `test_env::git_in`, or `test_env::git_in_with_input` when git
  reads standard input. A unit test does not write its own git helper function or closure around `test_env::git()`.
  It calls `test_env::git()` directly in the test function only when it needs the raw command. The same script
  rejects a local git helper in unit-test code.
- A test whose code under test runs git in the test process starts with `test_env::in_git_isolated_child()`.
- Run the tests with `cargo nextest run`. It is the supported test runner. Its setup script
  [test-git-env.sh](scripts/test-git-env.sh) gives every test process a git environment with no global or system
  config, ignore or attributes file. Product code that a test calls in its own process runs git with that environment.
- Its setup script [test-toolchain-path.sh](scripts/test-toolchain-path.sh) puts the bin folder of the toolchain that
  runs nextest first on `PATH`. A test then starts that toolchain's `cargo` and `rustc` directly, without the rustup
  proxy.
- Plain `cargo test` does not run the setup script. Its test processes are not isolated, so a global ignore or
  attributes file on your computer can change a test.
- A test that needs a global git config sets its own `GIT_CONFIG_GLOBAL` on the command or child process.
- The test shards run with the global git config of
  [hostile-git-config.sh](scripts/hostile-git-config.sh): a failing hooks path, signing on, an identity only from
  config, and a global ignore and attributes file, also in `~/.config/git`. A test that reads the global git setup
  fails there.

## A red main

`main` is red when CI fails on it. Then:

1. Whoever is free fixes the open issue labelled `main-red`.
2. Nobody merges unrelated changes until a fix or a revert merges.
3. If no fix merges within two hours of the failure, open a revert pull request for the commit that broke `main`.
   The owner merges the revert with bypass.

A failure of one of these on `main` makes `main` red and blocks merges:

- An Ubuntu job, the secret scan, the scripts job, a CodeQL scan or a broken workflow file.
- A macOS job: `python (macos-latest)` in CI, and the macOS suite when it runs on request.
- An unknown failed job. Treat it as required until you understand it.

A Windows-only failure gets the `main-windows` label instead. It is a signal, not a block.

### The watch

[Main watch](.github/workflows/main-watch.yml) reads CI and CodeQL runs on `main`.

- On a failure, it opens or updates one marked issue.
- On a success, it comments on the issue and closes it.
- It closes the issue only when the green run passed every job that failed before.
- It skips cancelled and inconclusive runs, and runs from forks and pull requests.

Do not close the watch issue by hand while `main` is still red. The next watch run opens a new one. Fix or revert
instead.

### Before you merge

[wait-checks.sh](scripts/wait-checks.sh) waits for the required checks on the head commit of the pull request. Its
header lists the exit codes. It does not check whether `main` is red. Before you merge an unrelated change, look for an
open `main-red` issue.
