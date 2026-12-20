#!/usr/bin/env bash
# The rustc wrapper of the coverage build (scripts/coverage-build.sh). Cargo runs it for each workspace crate only,
# so the coverage counters measure the workspace's own files and no dependency.
# - Each process writes its counters to the file that LLVM_PROFILE_FILE names. nextest's coverage profile sets it
#   for each test; see scripts/coverage-test.sh.
# - A process that starts with an empty environment has no LLVM_PROFILE_FILE. The link flags make it write to the
#   orphan folder of scripts/coverage-build.sh instead, so its counters are not lost. See .github/scripts/coverage-map.ts.
# - Counter relocation lets a process keep its counters in the file while it runs (continuous mode, %c in the file
#   name). A process that a test kills then keeps the counters that it reached, and leaves no half-written file.
# Cargo does not track the flags of this wrapper. Build into a clean target folder, or an old build stays in use.
set -euo pipefail
: "${ADLC_COVERAGE_OBJECT:?Run scripts/coverage-build.sh, which sets ADLC_COVERAGE_OBJECT.}"
rustc="$1"
shift
case " $* " in
  *" --crate-name "*)
    exec "$rustc" "$@" -C instrument-coverage -C llvm-args=-runtime-counter-relocation -C "link-arg=$ADLC_COVERAGE_OBJECT" \
      -C "link-arg=-Wl,--defsym=__llvm_profile_filename=adlc_orphan_profile_name" ;;
  *) exec "$rustc" "$@" ;;
esac
