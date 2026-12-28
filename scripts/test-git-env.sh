#!/usr/bin/env bash
# A nextest setup script: keep the global and system git setup of the computer out of every test process.
# nextest runs it before the tests and gives each test process the variables that it writes to $NEXTEST_ENV.
# A library call in a test runs git with the environment of the test process, so the test helpers in
# crates/adlc-conformance/src/test_env.rs cannot isolate that git. These variables do.
set -euo pipefail
: "${NEXTEST_ENV:?Run the tests with cargo nextest, which runs this script from .config/nextest.toml.}"
# A folder that is never created: git reads no global config, ignore or attributes file from it, and a
# `git config --global` write fails instead of leaving a file for a later test.
absent="${TMPDIR:-${TMP:-/tmp}}/adlc-absent-git-config-${NEXTEST_RUN_ID:-$$}"
{
  printf 'GIT_CONFIG_GLOBAL=%s\n' "$absent/gitconfig"
  # Git reads its default global ignore and attributes files, git/ignore and git/attributes, from here,
  # also when it reads no global config.
  printf 'XDG_CONFIG_HOME=%s\n' "$absent"
  printf 'GIT_CONFIG_NOSYSTEM=1\n'
  # ADLC reads no folder from the login shell of the computer: a check program that the
  # test PATH misses stays missing. A test that needs the login PATH sets its own value.
  printf 'ADLC_NEXT_LOGIN_PATH=\n'
  # Real runs notify by default when they finish or stop, and on macOS ADLC falls back to osascript.
  # A test must never show a notification on the desktop, so every test process gets a program that does
  # nothing. A test that checks notifications sets its own program. `.cargo/config.toml` covers plain
  # `cargo test` too; this script repeats the setting for nextest.
  printf 'ADLC_NEXT_NOTIFIER=/usr/bin/true\n'
} >> "$NEXTEST_ENV"
