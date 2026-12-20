#!/usr/bin/env bash
# The nextest wrapper of the coverage profile in .config/nextest.toml. It runs one test and keeps its coverage
# counters apart: every process of the test writes to ADLC_COVERAGE_DIR/<key>/, where <key> is a hash of the
# test's binary id and name. The folder also holds the test's name and the start and end of its run, in
# nanoseconds, so .github/scripts/coverage-map.ts can give a process without LLVM_PROFILE_FILE to its test.
set -uo pipefail
: "${ADLC_COVERAGE_DIR:?Set ADLC_COVERAGE_DIR to the folder for the coverage counters.}"
id="$NEXTEST_BINARY_ID $NEXTEST_TEST_NAME"
dir="$ADLC_COVERAGE_DIR/$(printf '%s' "$id" | sha256sum | cut -c1-32)"
mkdir -p "$dir"
printf '%s\n' "$id" > "$dir/test"
start=$(date +%s%N)
# %c keeps the counters in the file while the process runs. %p and %m give each process a file of its own.
LLVM_PROFILE_FILE="$dir/%c%p-%m.profraw" "$@"
status=$?
printf '%s %s\n' "$start" "$(date +%s%N)" > "$dir/window"
exit "$status"
