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
name="adlc-next-$version-aarch64-apple-darwin"
archive="$name.tar.gz"
if [[ "$output" == "$raw_dir" || -e "$output/$archive" || -L "$output/$archive" || -e "$output/SHA256SUMS.archives" || -L "$output/SHA256SUMS.archives" ]]; then
  echo 'Use a separate output directory without existing archive assets.' >&2
  exit 1
fi

tmp=$(mktemp -d "$output/.archive.XXXXXXXX")
cleanup() {
  local result=$?
  rm -rf "$tmp"
  if [[ $result -ne 0 ]]; then rm -f "$output/$archive" "$output/SHA256SUMS.archives"; fi
}
trap cleanup EXIT
(
  cd "$raw_dir"
  awk -v name="$name" '$2 == name { n++ } END { exit n != 1 }' SHA256SUMS
  shasum -a 256 --check --strict SHA256SUMS
)
mkdir "$tmp/input"
install -m 755 "$raw_dir/$name" "$tmp/input/adlc-next"
COPYFILE_DISABLE=1 tar -czf "$tmp/$archive" -C "$tmp/input" adlc-next
(cd "$tmp" && shasum -a 256 "$archive" > SHA256SUMS.archives)
mv "$tmp/$archive" "$output/$archive"
mv "$tmp/SHA256SUMS.archives" "$output/SHA256SUMS.archives"
