#!/usr/bin/env bash
# Write a global git config that breaks test fixtures which read it, and print its path.
# Run the tests with it: GIT_CONFIG_GLOBAL=$(bash scripts/hostile-git-config.sh <folder>) cargo nextest run --workspace
# With a second argument, also write the hostile ignore and attributes files into <config home>/git, the
# folder that git reads when no config names them: $XDG_CONFIG_HOME, or ~/.config without it.
set -euo pipefail
dir=${1:?Run: bash scripts/hostile-git-config.sh <folder for the config and its hooks> [config home]}
mkdir -p "$dir/hooks"
dir=$(cd "$dir" && pwd)
# Every hook fails, so a fixture commit, checkout or push that runs the global hooks path fails.
for hook in pre-commit prepare-commit-msg commit-msg pre-merge-commit pre-rebase post-checkout pre-push pre-receive update pre-applypatch applypatch-msg; do
  printf '#!/bin/sh\necho "hostile global hook %s ran: a test read the global git config." >&2\nexit 1\n' "$hook" > "$dir/hooks/$hook"
  chmod +x "$dir/hooks/$hook"
done
# The global ignore hides every untracked file. The global attributes turn diffs into "Binary files
# differ" and check files out with CRLF line endings. The first line marks a file as written here.
marker='# hostile test file written by scripts/hostile-git-config.sh'
printf '%s\n*\n' "$marker" > "$dir/ignore"
printf '%s\n* -diff eol=crlf\n' "$marker" > "$dir/attributes"
if [ -n "${2:-}" ]; then
  # Never replace a person's own ignore or attributes file: only a missing file or one written here.
  for name in ignore attributes; do
    target="$2/git/$name"
    if [ -e "$target" ] && [ "$(head -n 1 "$target")" != "$marker" ]; then
      echo "Refusing to replace $target: it is not a file that this script wrote. Name an empty config home, such as a new temporary folder." >&2
      exit 1
    fi
  done
  mkdir -p "$2/git"
  cp "$dir/ignore" "$dir/attributes" "$2/git/"
fi
# Signing on with no key fails each commit and tag. useConfigOnly fails a commit with no configured identity.
cat > "$dir/config" <<CONFIG
[core]
	hooksPath = $dir/hooks
	excludesFile = $dir/ignore
	attributesFile = $dir/attributes
[commit]
	gpgsign = true
[tag]
	gpgsign = true
[user]
	useConfigOnly = true
CONFIG
printf '%s\n' "$dir/config"
