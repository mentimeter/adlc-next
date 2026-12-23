#!/usr/bin/env bash
# Check that an adlc-next binary refuses every fixture step table.
set -euo pipefail
bin=${1:?Run: bash scripts/check-no-fixture-tables.sh <path to adlc-next>}
case $bin in /*|[A-Za-z]:*) ;; *) bin="$PWD/$bin" ;; esac
if [ ! -x "$bin" ]; then
  echo "Cannot execute adlc-next at $bin. Build it without fixture-tables: cargo build -p adlc-next --bin adlc-next, then pass the binary path to this script." >&2
  exit 1
fi
cd "${RUNNER_TEMP:-${TMPDIR:-/tmp}}"
for table in planning stubs signals-fixture build-steps; do
  if out=$(ADLC_NEXT_STEP_TABLE=$table "$bin" status 2>&1); then code=0; else code=$?; fi
  if [ "$code" -ne 2 ] || [[ "$out" != *"The \`$table\` step table is test-only."* ]]; then
    printf '%s\n' "$out" >&2
    echo "adlc-next accepted the $table step table (exit $code). Build it without fixture-tables: cargo build -p adlc-next --bin adlc-next." >&2
    exit 1
  fi
done
echo 'Fixture step tables refused: planning, stubs, signals-fixture, build-steps.'
