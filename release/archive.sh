#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 3 || ! $1 =~ ^[0-9A-Za-z][0-9A-Za-z.+-]*$ ]]; then
  echo 'Usage: bash release/archive.sh VERSION RAW_DIRECTORY OUTPUT_DIRECTORY' >&2
  exit 1
fi
version=$1
raw_dir=$(cd "$2" && pwd -P)
mkdir -p "$3"
output=$(cd "$3" && pwd -P)
targets=(aarch64-apple-darwin aarch64-unknown-linux-musl x86_64-unknown-linux-musl)
if [[ "$output" == "$raw_dir" || -n $(ls -A "$output") ]]; then
  echo 'Use a separate empty output directory.' >&2
  exit 1
fi

tmp=$(mktemp -d "$output/.archive.XXXXXXXX")
cleanup() {
  local result=$?
  rm -rf "$tmp"
  if [[ $result -ne 0 ]]; then
    for target in "${targets[@]}"; do rm -f "$output/adlc-next-$version-$target.tar.gz"; done
    rm -f "$output/SHA256SUMS"
  fi
}
trap cleanup EXIT
(
  cd "$raw_dir"
  if [[ ! -f SHA256SUMS || -L SHA256SUMS ]]; then
    echo 'SHA256SUMS must be a regular file and not a symlink.' >&2
    exit 1
  fi
  test "$(wc -l < SHA256SUMS)" -eq "${#targets[@]}"
  for target in "${targets[@]}"; do
    name="adlc-next-$version-$target"
    if [[ ! -f "$name" || -L "$name" ]]; then
      echo "$name must be a regular file and not a symlink." >&2
      exit 1
    fi
    awk -v name="$name" '$2 == name { n++ } END { exit n != 1 }' SHA256SUMS
  done
  shasum -a 256 --check --strict SHA256SUMS
)
mkdir "$tmp/input"
for target in "${targets[@]}"; do
  name="adlc-next-$version-$target"
  install -m 755 "$raw_dir/$name" "$tmp/input/adlc-next"
  COPYFILE_DISABLE=1 tar -czf "$tmp/$name.tar.gz" -C "$tmp/input" adlc-next
  rm "$tmp/input/adlc-next"
done
for target in "${targets[@]}"; do
  (cd "$tmp" && shasum -a 256 "adlc-next-$version-$target.tar.gz") >> "$tmp/SHA256SUMS"
done
for target in "${targets[@]}"; do mv "$tmp/adlc-next-$version-$target.tar.gz" "$output/"; done
mv "$tmp/SHA256SUMS" "$output/SHA256SUMS"
