# Test support and disk use

This folder holds the helpers that the integration tests of `adlc-next` share. This page explains why those tests can
use a lot of disk on Linux, and how the workspace keeps that in check.

## Why the tests are large

- Each integration test binary links the whole crate graph again. The `adlc-next` integration tests build as the nine
  test targets in [docs/testing.md](../../../../docs/testing.md#test-targets), and the CLI tests build as `cli`.
- Linux normally copies debug info into each executable. With many binaries, those copies take a lot of disk.
- The disk goes to linked binaries, not to running tests. The Serve process and scratch folders add little.

## How the workspace keeps it small

| Setting | Where | Effect |
|---|---|---|
| Line tables only for third-party crates | `[profile.dev.package."*"]` in [`Cargo.toml`](../../../../Cargo.toml) | Smaller debug info for dependencies |
| `incremental = false` | `[build]` in [`.cargo/config.toml`](../../../../.cargo/config.toml) | No incremental cache in `target/`. A rebuild after an edit takes longer |
| `-C split-debuginfo=unpacked` on Linux | [`.cargo/config.toml`](../../../../.cargo/config.toml) | Debug info stays in `.dwo` files, not in every binary |

Facts about the Linux flag:

- The `.dwo` files sit next to the compilation objects. Keep them when you debug. An executable alone lacks its full
  debug info.
- macOS and Windows keep their defaults.
- Stable Cargo profiles cannot scope `split-debuginfo` by OS. So this is a target flag, not a dev-profile setting.
- It applies to every Linux build with debug info, including custom profiles. The release profile has no debug info.
- Setting `RUSTFLAGS` or `CARGO_ENCODED_RUSTFLAGS` replaces the flag. It does not merge. You lose the disk saving.

## Rules for new tests

- Put a new test file in an existing target under `tests/<target>/` and add one `mod` line for it to that target's
  `main.rs`. Choose the target with the table in [docs/testing.md](../../../../docs/testing.md#test-targets). Cargo
  finds each `tests/<target>/main.rs` by itself, but not a module file inside a target.
- Load a shared fixture in a target's `main.rs` with a `#[path]` line when one of its modules uses it. A test module
  uses it as `crate::<name>`. Keep `main.rs` to comments, `mod` lines and `#[path]` lines.
- Keep a narrow helper out of [`mod.rs`](mod.rs). Declare it with `#[path]` in the target `main.rs` files that use it,
  so a change to the helper runs only those targets.
- Do not remove Serve coverage to save disk.
- [`Serve`](../../../adlc-conformance/src/core.rs) kills and waits for its child process when dropped.
- Make every test folder with [`Scratch`](../../../adlc-conformance/src/fixture.rs). It removes the folder when the test
  ends. Set `ADLC_KEEP_SCRATCH=1` to keep the folders; each test then prints the path it kept.
- Link the binary under test with `fixture::link_or_copy` instead of copying it, unless the test writes into the copy.
