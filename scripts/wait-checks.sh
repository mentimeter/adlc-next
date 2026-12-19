#!/usr/bin/env bash
# Wait until every required check of a PR exists on its head commit and passed.
# The state of main does not change the result; main watch reports failures on main.
# Exit: 0 passed, 1 failed check, 2 timeout, 4 the required checks of main could not be read.
# Usage: wait-checks.sh <pr> [minutes]
set -u
pr=$1; mins=${2:-60}; repo=${ADLC_REPO:-mentimeter/adlc-next}
if ! req=$(gh api "repos/$repo/rules/branches/main" --jq '[.[]|select(.type=="required_status_checks").parameters.required_status_checks[].context]|.[]'); then
  echo "BLOCKED: could not read the required checks of main in $repo. Check gh auth and the repository name, then retry."
  exit 4
fi
if [ -z "$req" ]; then
  echo "BLOCKED: main in $repo has no required checks, so there is nothing to wait for. Check the branch rules and the repository name, then retry."
  exit 4
fi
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
  if [ $ok = 1 ]; then
    echo "PASSED: all required checks on ${sha:0:7}"; exit 0
  fi
  sleep 30
done
echo "TIMEOUT after $mins min"; exit 2
