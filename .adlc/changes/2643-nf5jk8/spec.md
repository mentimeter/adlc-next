# Keep the global git config out of the config snapshot test

## Intent

One test in the evidence crate fails under plain `cargo test` when the person's global git config has an `includeIf` section. The test must give the same result on every machine. This is the first pull request of [issue 2643](https://github.com/mentimeter/adlc-next/issues/2643).

## Done when

1. The config snapshot test passes under `cargo nextest`, with all its assertions as they are today.
2. The same test passes under plain `cargo test`, outside the git isolation that nextest gives.

## Behavior choices

- No new test: the change only moves one existing test into a child process with a hidden global git config. Product code does not change.

## Out of scope

- Everything but PR 0 of the issue. This run ships PR 0 only; the other seven pull requests each get their own run.
- Changes to the code under test or to any assertion of the test.

## Changed tests

- `crates/adlc-evidence/src/memo.rs`: the test `config_snapshots_last_until_the_next_check_boundary` starts with the isolated-child guard.

---

## Appendix

### Links

- [`crates/adlc-evidence/src/memo.rs`](https://github.com/mentimeter/adlc-next/blob/69ea2517b3e22a2af78b49f3796bdf685f3e6288/crates/adlc-evidence/src/memo.rs#L1253-L1256): the test function; the guard goes at its start. Changes.
- [`crates/adlc-evidence/src/memo.rs`](https://github.com/mentimeter/adlc-next/blob/69ea2517b3e22a2af78b49f3796bdf685f3e6288/crates/adlc-evidence/src/memo.rs#L1318-L1330): the `an unchanged config keeps the list` assertion that fails with an included global config. Unchanged.
- [`crates/adlc-evidence/src/memo.rs`](https://github.com/mentimeter/adlc-next/blob/69ea2517b3e22a2af78b49f3796bdf685f3e6288/crates/adlc-evidence/src/memo.rs#L149-L178): `config_stamp` reads the global config and returns `None` when it holds an `[include`. Unchanged.
- [`crates/adlc-conformance/src/test_env.rs`](https://github.com/mentimeter/adlc-next/blob/69ea2517b3e22a2af78b49f3796bdf685f3e6288/crates/adlc-conformance/src/test_env.rs#L307-L344): `in_git_isolated_child` reruns the test in a child process with `isolate_git_config`. Unchanged.
- [`crates/adlc-paths/tests/it/planning_commit.rs`](https://github.com/mentimeter/adlc-next/blob/69ea2517b3e22a2af78b49f3796bdf685f3e6288/crates/adlc-paths/tests/it/planning_commit.rs#L29-L33): the same guard form. Unchanged.
- [`crates/adlc-evidence/Cargo.toml`](https://github.com/mentimeter/adlc-next/blob/69ea2517b3e22a2af78b49f3796bdf685f3e6288/crates/adlc-evidence/Cargo.toml#L41): `adlc-conformance` is already a dependency. Unchanged.

### Changes

- `crates/adlc-evidence/src/memo.rs`: add the `adlc_conformance::test_env::in_git_isolated_child()` early return as the first statement of `config_snapshots_last_until_the_next_check_boundary`. The parent process returns after the child passed; the child runs the unchanged body. `Check 1`, `Check 2`.

### Implementation choices

- Use the existing guard, not an environment-dependent assertion, as the request says.

### Test plan

- Unchanged: these tests call `in_git_isolated_child` or name a crate or tool, and the plan changes none of them.
  - `.github/scripts/ci-changes.test.ts`
  - `crates/adlc-core/tests/it/review.rs`
  - `crates/adlc-core/tests/it/review_statements.rs`
  - `crates/adlc-core/tests/it/worktree.rs`
  - `crates/adlc-paths/tests/it/minimal_commit.rs`
  - `crates/adlc-paths/tests/it/planning_commit.rs`
  - `crates/adlc-paths/tests/it/unlisted_programs.rs`
  - `crates/adlc-review/tests/it/harness.rs`
- Manual check before review: run Check 2 with `HOME` set to a scratch folder whose `.gitconfig` holds an `includeIf` section. It must pass. Without the guard it fails at the `an unchanged config keeps the list` assertion.

### Checks

Check 1: `cargo nextest run -p adlc-evidence --lib config_snapshots_last_until_the_next_check_boundary`
Check 2: `cargo test -p adlc-evidence --lib memo::tests::config_snapshots_last_until_the_next_check_boundary`
