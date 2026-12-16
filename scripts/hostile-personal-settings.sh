#!/usr/bin/env bash
# Write a hostile personal settings file into <home>/.config/adlc/settings.json.
# Every version of adlc-next refuses it, so any test that reads the computer's personal settings fails.
# Never replaces an existing file unless this script wrote it.
set -euo pipefail
home=${1:?Run: bash scripts/hostile-personal-settings.sh <home folder>}
target="$home/.config/adlc/settings.json"
# Invalid JSON with a marker on line 1, so this script recognises its own file and refuses to
# overwrite a person's real personal settings if run outside CI.
marker='// hostile test file written by scripts/hostile-personal-settings.sh'
if [ -e "$target" ] && [ "$(head -n 1 "$target")" != "$marker" ]; then
  echo "Refusing to replace $target: it is not a file that this script wrote. Name an empty home folder, such as a CI runner's home." >&2
  exit 1
fi
mkdir -p "$(dirname "$target")"
printf '%s\n{"pullRequest":{"hold":"hostile-personal-settings-read-by-test"}}\n' "$marker" > "$target"
