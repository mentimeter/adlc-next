#!/usr/bin/env bash
# Wait until every required check of a PR exists on its head commit and passed.
# Usage: wait-checks.sh <pr> [minutes]
set -u
pr=$1; mins=${2:-60}; repo=${ADLC_REPO:-mentimeter/adlc-next}
req=$(gh api "repos/$repo/rules/branches/main" --jq '[.[]|select(.type=="required_status_checks").parameters.required_status_checks[].context]|.[]')
for ((i=0; i<mins*2; i++)); do
  sha=$(gh pr view "$pr" -R "$repo" --json headRefOid --jq .headRefOid)
  runs=$(gh api "repos/$repo/commits/$sha/check-runs?per_page=100" --jq '.check_runs[]|"\(.name)\t\(.status)\t\(.conclusion)"')
  ok=1
  while IFS= read -r c; do
    line=$(printf '%s\n' "$runs" | awk -F'\t' -v n="$c" '$1==n' | tail -1)
    st=$(printf '%s' "$line" | cut -f2); co=$(printf '%s' "$line" | cut -f3)
    if [ -z "$line" ] || [ "$st" != completed ]; then ok=0; continue; fi
    if [ "$co" != success ]; then echo "FAILED: $c ($co) on ${sha:0:7}"; exit 1; fi
  done <<< "$req"
  [ $ok = 1 ] && { echo "PASSED: all required checks on ${sha:0:7}"; exit 0; }
  sleep 30
done
echo "TIMEOUT after $mins min"; exit 2
