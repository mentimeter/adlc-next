#!/usr/bin/env bash
# Run binary conformance and reject skips outside the host's allow-list.
set -euo pipefail

usage() {
  echo 'Run: bash scripts/ci-conformance.sh --check-log <log> <os> (Linux, macOS or Windows), or run it without arguments.' >&2
  exit 1
}

check_log() {
  local log=$1 os=$2 line skip id failed=0
  local vectors="$(dirname "${BASH_SOURCE[0]}")/../conformance/vectors/path-rules/tool-before.jsonl"
  case "$os" in
    Linux|macOS|Windows) ;;
    *) echo "Unknown OS: $os. Choose Linux, macOS or Windows for --check-log." >&2; exit 1 ;;
  esac
  if [ ! -f "$log" ] || [ ! -r "$log" ]; then
    echo "Cannot read log: $log. Run conformance again and pass its log to --check-log." >&2
    exit 1
  fi
  while IFS= read -r line || [ -n "$line" ]; do
    line=${line%$'\r'}
    # Nextest can wrap a line in ANSI color even when stdout is a pipe.
    while [[ $line =~ $'\033'\[[0-9\;]*m ]]; do
      line=${line/"${BASH_REMATCH[0]}"/}
    done
    case "$line" in
      *skipped:*)
        skip="skipped:${line#*skipped:}"
        # Only real symlink fixtures may be skipped on Windows.
        if [[ "$os" == Windows && "$skip" =~ ^skipped:\ (tool-before\.[^[:space:]]+)\ needs\ Unix\ symlinks\ \(fixture\.symlinks\)$ ]]; then
          id=${BASH_REMATCH[1]}
          # Requires compact JSON ("symlinks":[{); reformatting fails CI closed.
          if grep -F "\"id\":\"$id\"" "$vectors" | grep -Fq '"symlinks":[{'; then
            continue
          fi
        fi
        echo "$line" >&2
        failed=1 ;;
    esac
  done < "$log"
  if [ "$failed" -ne 0 ]; then
    echo 'Unexpected conformance skip. Install the named tool or fix the binary setup, then rerun bash scripts/ci-conformance.sh.' >&2
    exit 1
  fi
}

if [ "$#" -ne 0 ]; then
  [ "$#" -eq 3 ] && [ "$1" = --check-log ] || usage
  check_log "$2" "$3"
  exit 0
fi

cd "$(dirname "${BASH_SOURCE[0]}")/.."
trap 'echo "Conformance failed. Fix the error above, then rerun bash scripts/ci-conformance.sh." >&2' ERR
# Parallel mutant builds manage their own targets; an inherited target races them.
unset CARGO_TARGET_DIR
cargo build --locked -p adlc-next --bin adlc-next

os=${RUNNER_OS:-}
if [ -z "$os" ]; then
  case "$(uname -s)" in
    Linux) os=Linux ;;
    Darwin) os=macOS ;;
    MINGW*|MSYS*|CYGWIN*) os=Windows ;;
    *) echo 'Unknown host. Set RUNNER_OS to Linux, macOS or Windows and rerun this script.' >&2; exit 1 ;;
  esac
fi
if [ "$os" = Windows ]; then
  ADLC_NEXT_BIN="$(pwd -W)/target/debug/adlc-next.exe"
else
  ADLC_NEXT_BIN="$PWD/target/debug/adlc-next"
fi
export ADLC_NEXT_BIN
"$ADLC_NEXT_BIN" --version
bash scripts/check-no-fixture-tables.sh "$ADLC_NEXT_BIN"
log=$(mktemp "$PWD/target/ci-conformance.XXXXXX")
echo "Conformance log: $log"
# --no-capture would run the tests one at a time. Printing the output of every passing test keeps
# the tests in parallel and still puts each skipped: line in the log.
cargo nextest run --locked -p adlc-conformance --profile ci --success-output immediate 2>&1 | tee "$log"
check_log "$log" "$os"
