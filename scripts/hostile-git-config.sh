#!/usr/bin/env bash
# Write a global git config that breaks test fixtures which read it, and print its path.
# It also writes a global ignore and attributes file in <folder>/xdg/git, where git looks for them by default.
# Run the tests with both:
#   XDG_CONFIG_HOME=<folder>/xdg GIT_CONFIG_GLOBAL=$(bash scripts/hostile-git-config.sh <folder>) cargo nextest run --workspace
set -euo pipefail
dir=${1:?Run: bash scripts/hostile-git-config.sh <folder for the config and its hooks>}
mkdir -p "$dir/hooks"
dir=$(cd "$dir" && pwd)
# Every hook fails, so a fixture commit, checkout or push that runs the global hooks path fails.
for hook in pre-commit prepare-commit-msg commit-msg pre-merge-commit pre-rebase post-checkout pre-push pre-receive update pre-applypatch applypatch-msg; do
  printf '#!/bin/sh\necho "hostile global hook %s ran: a test read the global git config." >&2\nexit 1\n' "$hook" > "$dir/hooks/$hook"
  chmod +x "$dir/hooks/$hook"
done
# The global ignore hides every file, so a fixture that reads it commits nothing. The global attributes
# turn every file to CRLF line endings on checkout.
mkdir -p "$dir/xdg/git"
printf '*\n' > "$dir/xdg/git/ignore"
printf '* text eol=crlf\n' > "$dir/xdg/git/attributes"
# Signing on with no key fails each commit and tag. useConfigOnly fails a commit with no configured identity.
cat > "$dir/config" <<CONFIG
[core]
	hooksPath = $dir/hooks
	excludesFile = $dir/xdg/git/ignore
	attributesFile = $dir/xdg/git/attributes
[commit]
	gpgsign = true
[tag]
	gpgsign = true
[user]
	useConfigOnly = true
CONFIG
printf '%s\n' "$dir/config"
