# Test support and disk use

This folder holds the helpers that the core's integration tests share. This page explains why those tests can use a
lot of disk on Linux, and how the workspace keeps that in check.

## Why the tests are large

- Each top-level file in `tests/` links a separate integration test binary. Shared helpers do not make it one binary.
- Linux normally copies debug info into each executable. With many binaries, those copies take a lot of disk.
- The disk goes to linked binaries, not to running tests. The Serve process and scratch folders add little.

## How the workspace keeps it small

| Setting | Where | Effect |
|---|---|---|
| Line tables only for third-party crates | `[profile.dev.package."*"]` in [`Cargo.toml`](../../../../Cargo.toml) | Smaller debug info for dependencies |
| `-C split-debuginfo=unpacked` on Linux | [`.cargo/config.toml`](../../../../.cargo/config.toml) | Debug info stays in `.dwo` files, not in every binary |

Facts about the Linux flag:

- The `.dwo` files sit next to the compilation objects. Keep them when you debug. An executable alone lacks its full
  debug info.
- macOS and Windows keep their defaults.
- Stable Cargo profiles cannot scope `split-debuginfo` by OS. So this is a target flag, not a dev-profile setting.
- It applies to every Linux build with debug info, including custom profiles. The release profile has no debug info.
- Setting `RUSTFLAGS` or `CARGO_ENCODED_RUSTFLAGS` replaces the flag. It does not merge. You lose the disk saving.

## Rules for new tests

- Add cases to an existing test binary when you can. A new file in `tests/` adds a new binary.
- Do not remove Serve coverage to save disk.
- [`Serve`](../../../adlc-conformance/src/core.rs) kills and waits for its child process when dropped.
- Make every test folder with [`Scratch`](../../../adlc-conformance/src/fixture.rs). It removes the folder when the test
  ends. Set `ADLC_KEEP_SCRATCH=1` to keep the folders; each test then prints the path it kept.
- Link the binary under test with `fixture::link_or_copy` instead of copying it, unless the test writes into the copy.
- When the installed git lacks a feature that a check needs, call
  [`fixture::git_feature_missing`](../../../adlc-conformance/src/fixture.rs) and skip only that check. It prints
  `skipped: …`. CI sets `ADLC_TEST_REQUIRE_GIT_FEATURES=1`, which turns the skip into a failure.
