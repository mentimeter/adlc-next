#!/usr/bin/env bash
# Builds every test binary of the workspace with coverage counters and saves them as a nextest archive.
# Usage: scripts/coverage-build.sh <archive file> <orphan folder> [cargo package arguments, default --workspace]
# The orphan folder is an absolute path that the binaries keep. A process that starts with an empty environment
# writes its counters there, as <pid>-<signature>_0.profraw. Run the archive on a computer that can write to it.
set -euo pipefail
archive="${1:?Name the archive file.}"
orphans="${2:?Name the orphan folder, as an absolute path.}"
case "$orphans" in
  /*) ;;
  *) echo "The orphan folder must be an absolute path: $orphans" >&2; exit 1 ;;
esac
shift 2
packages=("$@")
[ ${#packages[@]} -gt 0 ] || packages=(--workspace)
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
object="$(mktemp -d)/orphan-profile-name.o"
# A C string that the --defsym flag of scripts/coverage-rustc.sh makes the default profile file name.
printf 'char adlc_orphan_profile_name[] = "%s/%%c%%p-%%m.profraw";\n' "$orphans" | cc -c -x c - -o "$object"
ADLC_COVERAGE_OBJECT="$object" RUSTC_WORKSPACE_WRAPPER="$root/scripts/coverage-rustc.sh" \
  cargo nextest archive --locked "${packages[@]}" --profile coverage --archive-file "$archive"
