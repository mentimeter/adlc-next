#!/usr/bin/env bash
# A nextest wrapper script for the coverage profile in .config/nextest.toml. nextest starts each test as
# `coverage-wrapper.sh <test binary> <arguments>`.
# The script gives each test its own folder under $COVERAGE_PROFILES. Every process of the test, also each
# adlc-next process that the test starts, writes its LLVM profile there. The folder also holds a file named
# `test`: the binary id, the test name and the path of the test binary, one per line.
# After the test, the script lists in `modules` the binaries that wrote a profile, and merges the profiles into
# test.profdata, which is about 20 times smaller, so the profiles of a shard fit on the disk. A profile that it cannot
# read is skipped; when it can read none, they all stay. $LLVM_BIN names the folder of llvm-profdata.
# .github/scripts/coverage-map.ts reads these folders. Without COVERAGE_PROFILES, the test runs as it is.
set -euo pipefail
if [ -n "${COVERAGE_PROFILES:-}" ]; then
  : "${NEXTEST_BINARY_ID:?Run the tests with cargo nextest --profile coverage.}"
  : "${NEXTEST_TEST_NAME:?Run the tests with cargo nextest --profile coverage.}"
  id=$(printf '%s %s' "$NEXTEST_BINARY_ID" "$NEXTEST_TEST_NAME" | sha256sum | cut -c1-32)
  folder="$COVERAGE_PROFILES/$id"
  mkdir -p "$folder"
  printf '%s\n%s\n%s\n' "$NEXTEST_BINARY_ID" "$NEXTEST_TEST_NAME" "$1" > "$folder/test"
  # %p: one file per process. %m: one file per binary, so two binaries never write to one file.
  export LLVM_PROFILE_FILE="$folder/%p-%m.profraw"
  status=0
  "$@" || status=$?
  shopt -s nullglob
  raw=("$folder"/*.profraw)
  # The binaries that wrote a profile, by the %m part of each file name. More than one means that the test started
  # another binary, such as adlc-next, whose code the export must read too.
  for file in "${raw[@]}"; do
    name=${file##*/}
    name=${name#*-}
    echo "${name%%_*}"
  done | sort -u > "$folder/modules"
  if [ "${#raw[@]}" -gt 0 ] && "${LLVM_BIN:+$LLVM_BIN/}llvm-profdata" merge -sparse --failure-mode=all -o "$folder/test.profdata" "${raw[@]}"; then
    rm -f "${raw[@]}"
  fi
  exit "$status"
fi
exec "$@"
