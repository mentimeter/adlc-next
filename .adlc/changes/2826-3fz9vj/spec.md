# Run the token lookup and file-settle tests on the shared clock

## Intent

Two time limits in the core and in the diff reader still read the system clock directly, so their tests wait in real time. This run moves them, and the core's and CLI's millisecond stamps, to the shared clock, so tests move time instead of waiting. It is the next part of [issue #2826](https://github.com/mentimeter/adlc-next/issues/2826).

## Done when

1. The diff reader caches a file's hash only when the file's times are more than two seconds older than the read. Its test moves a manual clock past the two seconds and does not sleep.
2. The GitHub token lookup still stops `gh` and times out at three seconds. Its test moves a manual clock by three seconds and does not wait three real seconds.

## Behavior choices

- No new test: in production the shared clock returns the system clock, so the product behaves the same. The two converted tests cover the new seam.
- The two limits keep their values and their boundaries: two seconds for the file settle age, three seconds for the token lookup.

## Out of scope

- The 15-second Git start check, the doctor probe limits and the other fixed waits in tests that start the core as a separate process. A clock that a test moves does not reach another process, so these need their own seam in a later change.
- The other direct clock reads in the core and the CLI, and a source check that lists them.
- The four tests that the issue names: on `main` they already start their time budget at the command.
- Deleting duplicate real-time tests and the list of test times before and after.

## Known gaps

- The token lookup test that runs a child which holds `gh` output open stays a real 150 ms test. It is the kept real test of that mechanism.

## Changed tests

- `crates/adlc-signals/src/diff.rs`: the file-settle test moves a manual clock instead of sleeping.
- `crates/adlc-core/src/github_token.rs`: the three-second test moves a manual clock, and the slow `gh` fixture writes a start marker.

## Outside states

- `gh auth token` — answers in time: the lookup returns the token. Test: `crates/adlc-next/tests/cli/doctor.rs`
- `gh auth token` — does not answer: the lookup stops `gh` and times out at three seconds. Test: `crates/adlc-next/tests/cli/doctor.rs`
- File system times — a file changed less than two seconds before the read: the reader does not cache its hash. Test: `crates/adlc-signals/tests/it/git_diff.rs`

---

## Appendix

### Links

- [`crates/adlc-base/src/clock.rs`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-base/src/clock.rs#L116-L172): the shared clock: `now`, `system_now`, `now_ms`, `poll_slice` and `wait_until`. Unchanged.
- [`crates/adlc-signals/src/diff.rs`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-signals/src/diff.rs#L1526-L1528): the read start time. Changes.
- [`crates/adlc-signals/src/diff.rs`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-signals/src/diff.rs#L1724-L1741): `Stamp::settled` and `SETTLE`. Unchanged.
- [`crates/adlc-signals/src/diff.rs`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-signals/src/diff.rs#L1977-L2026): the test that sleeps past `SETTLE`. Changes.
- [`crates/adlc-signals/Cargo.toml`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-signals/Cargo.toml#L17-L26): the crate reaches `adlc-base` only through `adlc-evidence`. Changes.
- [`crates/adlc-core/src/github_token.rs`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-core/src/github_token.rs#L29-L111): the lookup deadline and its poll loop. Changes.
- [`crates/adlc-core/src/github_token.rs`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-core/src/github_token.rs#L141-L221): the fake `gh` and the child test. Changes.
- [`crates/adlc-core/src/github_token.rs`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-core/src/github_token.rs#L515-L541): the three-second test, and the kept 150 ms test. The first changes.
- [`crates/adlc-core/src/engine.rs`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-core/src/engine.rs#L4983-L4987): `now_millis`. Changes.
- [`crates/adlc-next/src/completion.rs`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-next/src/completion.rs#L249-L253): `now_millis`. Changes.
- [`crates/adlc-packs/tests/support/advance.rs`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-packs/tests/support/advance.rs#L6-L45): `AdvanceAfter`, the pattern to copy. Unchanged.
- [`crates/adlc-core/src/engine.rs`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-core/src/engine.rs#L497-L514): the 15-second Git start check. Unchanged, out of scope.
- [`crates/adlc-core/src/doctor.rs`](https://github.com/mentimeter/adlc-next/blob/c904f0a2201867f46d2a76b2d081b22542e5e773/crates/adlc-core/src/doctor.rs#L99-L115): the doctor probe limits. Unchanged, out of scope.

### Changes

- `crates/adlc-signals/Cargo.toml`: add a direct `adlc-base` dependency. No check: build only.
- `crates/adlc-signals/src/diff.rs`: take the read start time from `adlc_base::clock::system_now()`. The settle rule stays. The test installs a `Manual` clock and calls `advance(SETTLE + 100 ms)` in place of the sleep; it keeps every assertion. Check 1.
- `crates/adlc-core/src/github_token.rs`: take the deadline and the remaining time from `adlc_base::clock::now()`, and sleep `adlc_base::clock::poll_slice` of the remaining time, capped at 10 ms as now. The `slow` fake `gh` touches a start marker before it sleeps. The three-second child test installs a `Manual` clock and moves it by `TIMEOUT` after the marker exists. It asserts the timeout error, and that the logical time moved is exactly `TIMEOUT`, in place of the wall-time range. Check 2.
- `crates/adlc-core/src/engine.rs`, `crates/adlc-next/src/completion.rs`: `now_millis` returns `adlc_base::clock::now_ms()`. No check: production returns the same value.

### Implementation choices

- The core test moves the clock with a small helper in the core test module, like `AdvanceAfter`. Do not move the packs helper to a shared crate in this change.
- The child test reads the manual clock on its own thread; the lookup runs on that thread, so `install` is enough.

### Test plan

- Unchanged: the shared clock's own tests cover the manual and the real clock.
  - `crates/adlc-base/src/clock.rs`
- Unchanged: the doctor test still stops a stalled `gh` through the real three-second lookup, across a process boundary.
  - `crates/adlc-next/tests/cli/doctor.rs`

### Checks

Check 1: `cargo nextest run -p adlc-signals stat_cache_skips_settled_files_and_never_hides_a_rewrite`
Check 2: `cargo nextest run -p adlc-core public_lookup_uses_the_three_second_timeout`
