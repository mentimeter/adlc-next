#!/bin/sh
# Install or update adlc-next. An agent can run it: without a terminal it never asks a question.
#
#   curl -fsSL https://raw.githubusercontent.com/mentimeter/adlc-next/main/install.sh | sh
#
# - It installs the newest published release, pre-releases included, drafts not. It needs curl, tar and sha256sum
#   or shasum. It downloads the archive for this computer and SHA256SUMS from the release, checks the archive against
#   SHA256SUMS, and checks that the new binary prints "adlc-next <version>".
# - Set ADLC_REF=<branch|tag|full commit> to build that ref from source instead. That needs git, cargo and rustc. It
#   never installs Rust; it prints how to install it. It builds with cargo install --locked, as adlc-next update does.
# - It replaces the adlc-next that PATH finds. Without one, it installs a release into ~/.local/bin, and a build into
#   the bin folder of CARGO_HOME (~/.cargo/bin). When that folder is not on PATH, doctor gets it first on PATH, and the
#   script prints the export line for the shell startup file.
# - It never installs a binary that is older than the installed core. The owner does that with adlc-next update in a
#   terminal, or with /adlc-next-update.
# - Then it runs adlc-next doctor, which updates the harnesses that are set up. Run the script again to update.
# - When no harness is set up, it offers adlc-next setup. In a terminal, setup asks for each harness that it finds.
#   Without a terminal, as in an agent's chat, it asks nothing: a next: line names the harnesses it found, so the
#   agent asks the person in its own way and runs adlc-next setup with the chosen names.
# - Each line for the reader starts with "adlc-next:". The last lines say what happened and what to do next.
#
# Safe to stop at any time:
# - Everything runs from main, which the last line calls. A download that stops early runs nothing.
# - The download and the build go to a temporary folder. The new binary replaces the old one in one rename, so a stop
#   at any point leaves the old binary or the new one, never half of one. The script removes its temporary files when
#   it stops.
#
# Exit codes:
#   0  Installed, and doctor ran without an error.
#   1  Another error, such as no writable temporary folder.
#   2  Usage: the script got an argument, or ADLC_REF is not a valid ref name.
#   3  This computer is not supported, or the newest release has no download for it.
#   4  A tool is missing: curl, tar or a SHA-256 tool for a release. For ADLC_REF: git, cargo or rustc is missing or
#      does not run, or rustc is too old.
#   5  The repository has no release to install, or ADLC_REF names no branch, tag or full commit of the repository.
#   6  The repository or the GitHub API cannot be reached.
#   7  The download, its check, the build or the install of the binary failed, or the target is a link or a folder.
#      The installed binary did not change.
#   8  adlc-next doctor failed. The new binary is installed.
#   9  The release or the build is older than the installed core. The installed binary did not change.
#   130, 143  Stopped by SIGINT or SIGTERM. The installed binary is the old one or the new one.

set -u

repository=https://github.com/mentimeter/adlc-next
api=https://api.github.com/repos/mentimeter/adlc-next
# The oldest Rust that builds the workspace: rust-version in the workspace Cargo.toml.
min_rust=1.95
script_url=https://raw.githubusercontent.com/mentimeter/adlc-next/main/install.sh

# Temporary paths that the exit trap removes.
work=
staged=

say() {
  printf 'adlc-next: %s\n' "$*"
}

# fail <code> <error> [<next action>]
fail() {
  code=$1
  say "error: $2"
  if [ $# -gt 2 ]; then
    say "next: $3"
  fi
  exit "$code"
}

# shellcheck disable=SC2329 # The exit trap calls it.
cleanup() {
  if [ -n "$staged" ]; then rm -f "$staged"; fi
  if [ -n "$work" ]; then rm -rf "$work"; fi
}

# The exit status of a stop by a signal. The exit trap then removes the temporary files.
# shellcheck disable=SC2329 # The INT and TERM traps call it.
stopped() {
  trap - INT TERM
  say "stopped. The installed binary did not change, or the new one is in place. Run this install again to finish."
  exit "$1"
}

# True when Rust version $1 (major.minor) is older than version $2.
older_rust() {
  [ "${1%%.*}" -lt "${2%%.*}" ] || { [ "${1%%.*}" -eq "${2%%.*}" ] && [ "${1#*.}" -lt "${2#*.}" ]; }
}

# The version line of the binary $1, with its build time in UTC. Empty when it does not run.
version_line() {
  TZ=UTC "$1" --version 2>/dev/null </dev/null | head -n 1
}

# True when the adlc-next of version line $1 is newer than the one of version line $2, in the order of the run's
# writer (contract §13): a newer version is newer; with the same version, a later build time is newer when both
# lines have one. Lines that cannot be ordered are not newer.
newer_core() {
  printf '%s\n%s\n' "$1" "$2" | awk '
    function parse(line, out,    words, version, n, core, pre) {
      split(line, words, " ")
      version = words[2]
      sub(/\+.*/, "", version)
      out["pre"] = ""
      if (index(version, "-") > 0) {
        out["pre"] = substr(version, index(version, "-") + 1)
        version = substr(version, 1, index(version, "-") - 1)
      }
      n = split(version, core, ".")
      if (n != 3) return 0
      for (i = 1; i <= 3; i++) {
        if (core[i] !~ /^[0-9]+$/) return 0
        out[i] = core[i] + 0
      }
      out["time"] = ""
      if (match(line, /, [0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9] [0-9][0-9]:[0-9][0-9] UTC\)/))
        out["time"] = substr(line, RSTART + 2, 16)
      return 1
    }
    # 1 when pre-release a is newer than b, -1 when older, 0 when equal. No pre-release is newer than any.
    function compare_pre(a, b,    x, y, nx, ny, i) {
      if (a == b) return 0
      if (a == "") return 1
      if (b == "") return -1
      nx = split(a, x, ".")
      ny = split(b, y, ".")
      for (i = 1; i <= nx && i <= ny; i++) {
        if (x[i] == y[i]) continue
        if (x[i] ~ /^[0-9]+$/ && y[i] ~ /^[0-9]+$/) return (x[i] + 0 > y[i] + 0) ? 1 : -1
        if (x[i] ~ /^[0-9]+$/) return -1
        if (y[i] ~ /^[0-9]+$/) return 1
        return (x[i] > y[i]) ? 1 : -1
      }
      return (nx > ny) ? 1 : (nx < ny) ? -1 : 0
    }
    NR == 1 { line_a = $0 }
    NR == 2 { line_b = $0 }
    END {
      if (!parse(line_a, a) || !parse(line_b, b)) exit 1
      for (i = 1; i <= 3; i++) {
        if (a[i] > b[i]) exit 0
        if (a[i] < b[i]) exit 1
      }
      order = compare_pre(a["pre"], b["pre"])
      if (order > 0) exit 0
      if (order < 0) exit 1
      if (a["time"] != "" && b["time"] != "" && a["time"] > b["time"]) exit 0
      exit 1
    }'
}

# Sets os and platform: the target name in the release archives for this computer.
check_computer() {
  # The platforms of the guide's "What you need" table.
  supported="adlc-next runs on macOS on Apple silicon, or Linux (x64 or arm64). Windows and Intel Macs are not supported."
  os=$(uname -s 2>/dev/null) || os=unknown
  arch=$(uname -m 2>/dev/null) || arch=unknown
  case $os in
    Darwin)
      # A shell under Rosetta reports x86_64 on Apple silicon too.
      if [ "$arch" != arm64 ] && [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" != 1 ]; then
        fail 3 "this Mac has an Intel processor. $supported"
      fi
      platform=aarch64-apple-darwin
      ;;
    Linux)
      case $arch in
        x86_64 | amd64) platform=x86_64-unknown-linux-musl ;;
        aarch64 | arm64) platform=aarch64-unknown-linux-musl ;;
        *) fail 3 "this Linux computer has a $arch processor. $supported" ;;
      esac
      ;;
    *) fail 3 "this computer runs $os. $supported" ;;
  esac
}

check_tools() {
  rustup_install="install Rust without a prompt: curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y && . \"\$HOME/.cargo/env\" (or with Homebrew: brew install rustup && export PATH=\"\$(brew --prefix rustup)/bin:\$PATH\" && rustup default stable). Then run this install again in the same shell."
  if ! command -v git >/dev/null 2>&1; then
    fail 4 "git is not on PATH." "install git 2.39 or newer, then run this install again."
  fi
  for tool in cargo rustc; do
    if ! command -v "$tool" >/dev/null 2>&1; then
      fail 4 "$tool is not on PATH. adlc-next builds from source, so it needs Rust $min_rust or newer." "$rustup_install"
    fi
  done
  if ! cargo --version >/dev/null 2>&1 </dev/null; then
    fail 4 "cargo is on PATH but does not run." "run rustup default stable, then run this install again."
  fi
  if ! rustc_line=$(rustc --version 2>&1 </dev/null); then
    fail 4 "rustc is on PATH but does not run: $(printf '%s\n' "$rustc_line" | head -n 1)" \
      "run rustup default stable, then run this install again."
  fi
  rust=$(printf '%s\n' "$rustc_line" | sed -n 's/^rustc \([0-9][0-9]*\.[0-9][0-9]*\)\..*/\1/p' | head -n 1)
  if [ -z "$rust" ]; then
    fail 4 "cannot read the Rust version from: $rustc_line" "run rustup default stable, then run this install again."
  fi
  if older_rust "$rust" "$min_rust"; then
    if command -v rustup >/dev/null 2>&1; then
      fail 4 "rustc is $rust, and adlc-next needs Rust $min_rust or newer." \
        "run rustup update stable, then run this install again. If rustc still reports $rust, run rustup default stable first."
    fi
    fail 4 "rustc is $rust, and adlc-next needs Rust $min_rust or newer." "$rustup_install"
  fi
}

# Sets sha_tool. A release install needs curl, tar and a SHA-256 tool, and no git or Rust.
check_release_tools() {
  for tool in curl tar; do
    if ! command -v "$tool" >/dev/null 2>&1; then
      fail 4 "$tool is not on PATH. The install downloads a release with curl, tar and sha256sum or shasum." \
        "install $tool, then run this install again."
    fi
  done
  if command -v sha256sum >/dev/null 2>&1; then
    sha_tool=sha256sum
  elif command -v shasum >/dev/null 2>&1; then
    sha_tool=shasum
  else
    fail 4 "neither sha256sum nor shasum is on PATH, so the install cannot check the download." \
      "install coreutils (sha256sum) or perl (shasum), then run this install again."
  fi
}

# The SHA-256 of file $1 in lowercase hex. Empty when the tool fails.
sha256_of() {
  if [ "$sha_tool" = sha256sum ]; then
    sha256sum "$1" 2>/dev/null </dev/null
  else
    shasum -a 256 "$1" 2>/dev/null </dev/null
  fi | awk 'NR == 1 { print tolower($1) }'
}

# fetch <file> <url> [<curl argument>...]: downloads url into file over HTTPS only. On a failure it sets fetch_error
# to the first line of curl's error.
fetch() {
  out=$1
  from=$2
  shift 2
  if curl -fsSL --proto '=https' --tlsv1.2 --connect-timeout 30 --retry 2 "$@" -o "$out" "$from" \
    2>"$work/curl.log" </dev/null; then
    return 0
  fi
  fetch_error=$(head -n 1 "$work/curl.log")
  [ -n "$fetch_error" ] || fetch_error="curl failed"
  return 1
}

# json_values <pattern>: reads JSON on stdin and prints "<path><tab><value>" for each scalar whose path matches the
# extended regular expression <pattern>. A path joins object keys and array indexes with dots, such as
# 0.assets.1.name. A string keeps its JSON escapes. It builds only the values that match, so a long release note
# costs little. Input that is not JSON gives no line or lines that the caller's checks refuse.
json_values() {
  # awk -v would read the backslashes of the pattern as escapes, so the pattern comes through the environment.
  WANT=$1 LC_ALL=C awk '
    BEGIN { want = ENVIRON["WANT"] }
    function path(   part) {
      if (depth == 0) return ""
      part = (kind[depth] == "{") ? key[depth] : count[depth]
      return (prefix[depth] == "") ? part : prefix[depth] "." part
    }
    {
      n = split($0, ch, "")
      if (n != length($0)) {
        n = length($0)
        for (i = 1; i <= n; i++) ch[i] = substr($0, i, 1)
      }
      i = 1
      while (i <= n) {
        c = ch[i]
        if (c == "{" || c == "[") {
          here = path()
          depth++
          kind[depth] = c
          prefix[depth] = here
          count[depth] = 0
          key[depth] = ""
          expect_key = (c == "{")
          i++
        } else if (c == "}" || c == "]") {
          if (depth > 0) depth--
          expect_key = 0
          i++
        } else if (c == ",") {
          if (kind[depth] == "[") count[depth]++
          else expect_key = 1
          i++
        } else if (c == ":") {
          expect_key = 0
          i++
        } else if (c == " " || c == "\t" || c == "\r") {
          i++
        } else if (c == "\"") {
          # JSON strings never hold a raw line break, so a string ends on its own line.
          j = i + 1
          while (j <= n && ch[j] != "\"") j += (ch[j] == "\\") ? 2 : 1
          if (j > n) exit
          is_key = (kind[depth] == "{" && expect_key)
          if (is_key || path() ~ want) {
            text = ""
            for (k = i + 1; k < j; k++) text = text ch[k]
            if (is_key) key[depth] = text
            else printf "%s\t%s\n", path(), text
          }
          i = j + 1
        } else {
          j = i
          while (j <= n && index(",}]: \t\r", ch[j]) == 0) j++
          if (path() ~ want) {
            text = ""
            for (k = i; k < j; k++) text = text ch[k]
            printf "%s\t%s\n", path(), text
          }
          i = j
        }
      }
    }'
}

# Reads the release list of json_values on stdin. Prints the tag of the first release that is not a draft and whose
# tag is a strict version tag, then the names of its files, one on each line. The list comes newest first.
newest_release() {
  LC_ALL=C awk -F '\t' '
    {
      split($1, part, ".")
      r = part[1]
      if (!(r in seen)) { seen[r] = 1; order[++releases] = r }
      if (part[2] == "tag_name") tag[r] = $2
      else if (part[2] == "draft") draft[r] = $2
      else if (part[2] == "assets") files[r] = files[r] $2 "\n"
    }
    END {
      for (k = 1; k <= releases; k++) {
        r = order[k]
        if (draft[r] != "false" || length(tag[r]) > 64) continue
        if (tag[r] !~ /^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$/) continue
        printf "%s\n%s", tag[r], files[r]
        exit
      }
    }'
}

# Sets tag, release_version, archive and release_files: the newest published release, and its archive for this
# computer.
find_release() {
  if ! fetch "$work/releases.json" "$api/releases?per_page=20" -H 'Accept: application/vnd.github+json'; then
    fail 6 "cannot read the releases of $repository: $fetch_error" \
      "check the network connection, then run this install again. GitHub answers 60 requests an hour without a sign-in; after an error 403 or 429, wait up to an hour."
  fi
  release_files=$(json_values '^[0-9]+\.(tag_name|draft|assets\.[0-9]+\.name)$' <"$work/releases.json" | newest_release)
  tag=$(printf '%s\n' "$release_files" | head -n 1)
  if [ -z "$tag" ]; then
    fail 5 "$repository has no published release that this install can read." \
      "build from source instead: curl -fsSL $script_url | ADLC_REF=main sh"
  fi
  release_version=${tag#v}
  archive=adlc-next-$release_version-$platform.tar.gz
  if ! printf '%s\n' "$release_files" | tail -n +2 | grep -qxF "$archive"; then
    fail 3 "the newest release, $tag, has no download for this computer ($platform). The installed binary did not change." \
      "build from source instead, which needs Rust: curl -fsSL $script_url | ADLC_REF=main sh"
  fi
  if ! printf '%s\n' "$release_files" | tail -n +2 | grep -qxF SHA256SUMS; then
    fail 7 "the newest release, $tag, has no SHA256SUMS file, so its download cannot be checked. The installed binary did not change." \
      "build from source instead, which needs Rust: curl -fsSL $script_url | ADLC_REF=main sh"
  fi
}

# The version line of the release for the order of the run's writer (§13). When the installed core has the same
# version and a build time, it adds the commit time of the release's tag, as adlc-next update does. Without that time,
# the release is older only when its version is lower.
release_order_line() {
  line="adlc-next $release_version"
  case $current in
    "adlc-next $release_version ("*" UTC)"*) ;;
    *)
      printf '%s\n' "$line"
      return
      ;;
  esac
  if fetch "$work/commit.json" "$api/commits/$tag" -H 'Accept: application/vnd.github+json'; then
    committed=$(json_values '^commit\.committer\.date$' <"$work/commit.json" | head -n 1 | cut -f 2)
    case $committed in
      [0-9][0-9][0-9][0-9]-[0-1][0-9]-[0-3][0-9]T[0-2][0-9]:[0-5][0-9]:[0-6][0-9]Z)
        line="$line ($tag, $(printf '%s' "$committed" | cut -c 1-10) $(printf '%s' "$committed" | cut -c 12-16) UTC)"
        ;;
    esac
  fi
  printf '%s\n' "$line"
}

download_release() {
  release_line="adlc-next $release_version"
  # Without a terminal, nobody confirms a step back, as with adlc-next update (update-older).
  if [ -n "$current" ] && newer_core "$current" "$(release_order_line)"; then
    fail 9 "the newest release, $tag, is older than the installed core ($(printf '%s' "$current" | sed 's/ https:.*//')). The installed binary did not change." \
      "keep the installed core, or run this install with ADLC_REF=main to build main. To step back to $tag, ask the owner to type /adlc-next-update release $tag in the chat, or to run adlc-next update $tag in a terminal, where it asks them first."
  fi
  say "Downloading adlc-next $release_version ($archive)."
  for name in "$archive" SHA256SUMS; do
    if ! fetch "$work/$name" "$repository/releases/download/$tag/$name"; then
      fail 7 "cannot download $name of release $tag: $fetch_error. The installed binary did not change." \
        "check the network connection, then run this install again."
    fi
  done
  expected=$(LC_ALL=C awk -v name="$archive" '
    {
      sub(/\r$/, "")
      file = $0
      sub(/^[^ \t]+[ \t]+/, "", file)
      sub(/^\*/, "", file)
      if (file == name && length($1) == 64 && $1 ~ /^[0-9A-Fa-f]+$/) { print tolower($1); exit }
    }' "$work/SHA256SUMS")
  report="run this install again. If it fails again, report it with the release name at $repository/issues"
  if [ -z "$expected" ]; then
    fail 7 "SHA256SUMS of release $tag does not list $archive. The installed binary did not change." "$report"
  fi
  if [ "$(sha256_of "$work/$archive")" != "$expected" ]; then
    fail 7 "the download of $archive does not match its checksum. The installed binary did not change." "$report"
  fi
  # The archive holds exactly one regular file, adlc-next.
  if ! entries=$(tar -tzf "$work/$archive" 2>/dev/null </dev/null); then
    fail 7 "tar cannot read $archive. The installed binary did not change." "$report"
  fi
  entries=$(printf '%s\n' "$entries" | sed 's|^\./||' | grep -v '^$')
  if [ "$entries" != adlc-next ]; then
    fail 7 "$archive holds other files than adlc-next. The installed binary did not change." "$report"
  fi
  unpacked=$work/unpacked/adlc-next
  if ! mkdir "$work/unpacked" || ! tar -xzf "$work/$archive" -C "$work/unpacked" </dev/null ||
    [ ! -f "$unpacked" ] || [ -L "$unpacked" ] || ! chmod 755 "$unpacked"; then
    fail 7 "adlc-next in $archive is not a regular file. The installed binary did not change." "$report"
  fi
  built_line=$(version_line "$unpacked")
  if [ "$built_line" != "$release_line" ]; then
    fail 7 "the binary in $archive prints \"$built_line\", not \"$release_line\". The installed binary did not change." \
      "$report"
  fi
  install_binary "$unpacked"
}

# Sets commit and branch from ref.
resolve_ref() {
  case $ref in
    '' | -* | /* | .* | */ | *. | *..* | *//* | *.lock | *[!A-Za-z0-9._/-]*)
      fail 2 "ADLC_REF=$ref is not a branch, tag or commit name." \
        "set ADLC_REF to a branch, a tag or a full 40-character commit, or leave it unset to install the newest release."
      ;;
  esac
  hex=$(printf '%s' "$ref" | tr 'A-F' 'a-f')
  case $hex in
    *[!0-9a-f]*) full_commit=no ;;
    *) if [ ${#hex} -eq 40 ]; then full_commit=yes; else full_commit=no; fi ;;
  esac
  if [ $full_commit = yes ]; then
    commit=$hex
    branch=
    return
  fi
  if ! refs=$(GIT_TERMINAL_PROMPT=0 git ls-remote "$repository" "refs/heads/$ref" "refs/tags/$ref" "refs/tags/$ref^{}" 2>"$work/ls-remote.log" </dev/null); then
    fail 6 "cannot reach $repository: $(head -n 1 "$work/ls-remote.log")" \
      "check the network connection, then run this install again."
  fi
  # A branch wins over a tag of the same name. An annotated tag names its commit in the ^{} line.
  commit=$(pick_ref "refs/heads/$ref")
  [ -n "$commit" ] || commit=$(pick_ref "refs/tags/$ref^{}")
  [ -n "$commit" ] || commit=$(pick_ref "refs/tags/$ref")
  if [ -z "$commit" ]; then
    case $hex in
      *[!0-9a-f]*) ;;
      *)
        if [ ${#hex} -ge 7 ]; then
          fail 5 "no branch or tag $ref in $repository." "a commit needs all 40 characters: set ADLC_REF to the full commit."
        fi
        ;;
    esac
    fail 5 "no branch or tag $ref in $repository." \
      "check the name, or set ADLC_REF to a full 40-character commit."
  fi
  branch=$ref
}

pick_ref() {
  printf '%s\n' "$refs" | awk -F '\t' -v name="$1" '$2 == name { print $1; exit }'
}

# Sets target: the adlc-next that PATH finds when it is a file of its own. Else a release goes into ~/.local/bin, which
# needs no Rust, and a build goes into the bin folder of CARGO_HOME. A link, such as an npm install, stays.
pick_target() {
  found=$(command -v adlc-next 2>/dev/null) || found=
  case $found in
    /*) ;;
    *) found= ;;
  esac
  if [ -n "$found" ] && [ -f "$found" ] && [ ! -L "$found" ] && [ -w "$(dirname "$found")" ]; then
    target=$found
  elif [ -z "$ref" ]; then
    target=$HOME/.local/bin/adlc-next
  else
    target=${CARGO_INSTALL_ROOT:-${CARGO_HOME:-$HOME/.cargo}}/bin/adlc-next
  fi
  target_dir=$(dirname "$target")
}

build_and_install() {
  say "Building adlc-next $ref at $short. This takes about 3–5 minutes on a first build."
  if ! (
    export CARGO_NET_GIT_FETCH_WITH_CLI=true GIT_TERMINAL_PROMPT=0 ADLC_BUILD_COMMIT="$commit"
    unset ADLC_BUILD_COMMIT_TIME
    if [ -n "$branch" ]; then export ADLC_BUILD_BRANCH="$branch"; else unset ADLC_BUILD_BRANCH; fi
    # cargo warns when the install root is not on PATH. The binary moves into place later.
    PATH="$PATH:$work/root/bin"
    exec cargo install --locked --git "$repository" --rev "$commit" --root "$work/root" adlc-next </dev/null
  ); then
    fail 7 "the build of $ref at $short failed. The installed binary did not change." \
      "read the cargo output above, fix the cause, then run this install again."
  fi
  built=$work/root/bin/adlc-next
  if [ ! -x "$built" ]; then
    fail 7 "cargo finished, but $built is missing. The installed binary did not change." \
      "read the cargo output above, then run this install again."
  fi
  built_line=$(version_line "$built")
  if [ -z "$built_line" ]; then
    fail 7 "the new binary does not run. The installed binary did not change." \
      "read the cargo output above, then run this install again."
  fi
  # Without a terminal, nobody confirms a step back, as with adlc-next update (update-older).
  if [ -n "$current" ] && newer_core "$current" "$built_line"; then
    command=$(if [ "$ref" = main ]; then echo main; else echo "branch $ref"; fi)
    fail 9 "the build of $ref at $short ($(printf '%s' "$built_line" | sed 's/ https:.*//')) is older than the installed core ($(printf '%s' "$current" | sed 's/ https:.*//')). The installed binary did not change." \
      "ask the owner to type /adlc-next-update $command in the chat, or to run adlc-next update in a terminal, where it asks them first."
  fi
  install_binary "$built"
}

# Copies the binary $1 beside the target and renames it over the target, so that a running adlc-next keeps its file
# and never sees half a binary.
install_binary() {
  # shellcheck disable=SC2174 # Only the bin folder gets mode 755; a new parent such as ~/.local keeps the umask.
  if ! mkdir -p -m 755 "$target_dir" || ! staged=$(mktemp "$target_dir/.adlc-next.install.XXXXXX"); then
    staged=
    fail 7 "cannot write to $target_dir. The installed binary did not change." \
      "make $target_dir writable, then run this install again."
  fi
  if ! cp "$1" "$staged" || ! chmod 755 "$staged"; then
    fail 7 "cannot install the binary as $target." "make $target_dir writable, then run this install again."
  fi
  # Check again just before the rename: mv -f replaces a link and moves the file into a folder.
  refuse_unsafe_target
  if ! mv -f "$staged" "$target"; then
    fail 7 "cannot install the binary as $target." "make $target_dir writable, then run this install again."
  fi
  staged=
}

# True when the target is a link, or exists and is not a regular file, such as a folder. mv -f would replace the link
# or move the new binary into the folder.
unsafe_target() {
  [ -L "$target" ] || { [ -e "$target" ] && [ ! -f "$target" ]; }
}

refuse_unsafe_target() {
  if unsafe_target; then
    fail 7 "$target is a link or a folder, not a file, so the install does not replace it. The installed binary did not change." \
      "move $target away, or put a writable adlc-next file first on PATH, then run this install again."
  fi
}

report_restart() {
  log=$1
  # The OpenChamber app and its background server, and any other OpenCode server of this user.
  # - The server processes set their own title, such as "OpenChamber Server" followed by spaces. pgrep -f then sees
  #   the title and more text after it, so the patterns match the whole command line and are not anchored to its end.
  # - On macOS, pgrep and pkill skip their own ancestors unless -a is given. A command that an agent starts inside
  #   OpenChamber has the server as an ancestor.
  # - The bracket in [.] and the group in (^|/) keep each pattern from matching the shell that holds it.
  mac_restart="nohup sh -c 'osascript -e \"quit app \\\"OpenChamber\\\"\"; u=\$(id -u); p=\"OpenChamber (Server|Git)|OpenChamber[.]app/Contents/Resources/opencode-server|^OpenCode +|(^|/)opencode serve\"; pkill -a -u \$u -f \"\$p\"; i=0; while pgrep -a -u \$u -f \"\$p\" >/dev/null && [ \$i -lt 15 ]; do sleep 1; i=\$((i+1)); done; pkill -9 -a -u \$u -f \"\$p\"; open -a OpenChamber' >/dev/null 2>&1 &"
  linux_stop="pkill -u \"\$(id -u)\" -f 'OpenChamber (Server|Git)|^OpenCode +|(^|/)opencode serve'"

  # doctor prints "plugin: installed" for a first install, and "plugin: updated, restart OpenCode once" when it
  # replaced a plugin that cannot reload its code.
  if grep -q -e '^plugin: installed ' -e '^plugin: updated, restart OpenCode once ' "$log"; then
    say "next: restart OpenCode once, so that it loads the adlc-next plugin. A restart ends the chat sessions, so a person runs it, not the agent."
    if [ "$os" = Darwin ]; then
      say "restart OpenChamber (app and background server): $mac_restart"
      say "restart OpenCode in a terminal: quit opencode, then start it again."
    else
      say "restart OpenCode: quit every opencode window, stop the OpenCode servers with: $linux_stop , then start OpenCode or OpenChamber again."
    fi
  elif grep -q '^claude-code-adapter: updated' "$log"; then
    say "next: start a new Claude Code session, so that it loads the updated adlc-next hooks. Running sessions keep the old ones."
  elif grep -q '^plugin: disabled' "$log"; then
    say "next: the OpenCode integration is disabled. Run adlc-next setup opencode to turn it back on, then restart OpenCode once."
  else
    say "next: none. Running OpenCode sessions switch to the new core on their next adlc_next call, so no restart is needed."
  fi
}

# Whether doctor found no harness set up: no OpenCode plugin and no Claude Code adapter.
nothing_set_up() {
  grep -q '^plugin: not set up' "$1" && ! grep -q '^claude-code-adapter:' "$1"
}

# Offer adlc-next setup. A person in a terminal answers setup's own questions. An agent gets the harnesses that setup
# found, and asks the person in whatever way its harness can.
offer_setup() {
  harnesses=$("$target" setup --detect </dev/null 2>/dev/null | tr -d ' \n' |
    sed -n 's/.*"found":\[\([^]]*\)\].*/\1/p' | tr -d '"' | tr ',' ' ')
  if [ -z "$harnesses" ]; then
    say "next: no agent harness is set up, and none was found. Install OpenCode or Claude Code, then run $run_as setup."
    return
  fi
  names=$(printf '%s' "$harnesses" | sed 's/ /, /g')
  if [ -t 1 ] && { : </dev/tty; } 2>/dev/null; then
    say "setup: adlc-next works through an agent harness. Found: $names."
    if "$target" setup </dev/tty; then
      say "next: restart each harness that setup set up, as its lines above say."
    else
      say "next: setup did not finish. Fix what its last line says, then run $run_as setup."
    fi
    return
  fi
  say "next: no agent harness is set up. Ask the person which of these to set up: $names. Then run $run_as setup with the chosen names, for example: $run_as setup $harnesses"
}

main() {
  if [ $# -gt 0 ]; then
    fail 2 "install.sh takes no arguments." \
      "set ADLC_REF to build a branch, a tag or a commit from source, for example: curl -fsSL $script_url | ADLC_REF=main sh"
  fi
  trap cleanup EXIT
  trap 'stopped 130' INT
  trap 'stopped 143' TERM

  # An empty ADLC_REF counts as unset.
  ref=${ADLC_REF:-}
  check_computer
  if [ -n "$ref" ]; then check_tools; else check_release_tools; fi

  start=$(pwd) || start=$HOME
  work=$(mktemp -d "${TMPDIR:-/tmp}/adlc-next-install.XXXXXX") || {
    work=
    fail 1 "cannot create a temporary folder." "set TMPDIR to a writable folder, then run this install again."
  }
  # Build in an empty folder, so that a rust-toolchain file of the current folder does not pick the toolchain.
  cd "$work" || fail 1 "cannot enter $work." "set TMPDIR to a writable folder, then run this install again."

  if [ -n "$ref" ]; then
    resolve_ref
    short=$(printf '%s' "$commit" | cut -c 1-8)
  else
    find_release
  fi
  pick_target
  # Before any download or build.
  refuse_unsafe_target

  current=
  if [ -x "$target" ]; then
    current=$(version_line "$target")
  fi
  if [ -z "$ref" ]; then
    if [ "$current" = "adlc-next $release_version" ]; then
      say "adlc-next $release_version is already installed in $target. Nothing to download."
    else
      download_release
    fi
  else
    case $current in
      *"/commit/$commit"*) say "adlc-next $ref at $short is already installed in $target. Nothing to build." ;;
      *) build_and_install ;;
    esac
  fi

  if ! version=$("$target" --version 2>&1 </dev/null); then
    fail 7 "the installed binary does not run: $(printf '%s\n' "$version" | head -n 1)" \
      "read the error, then run this install again."
  fi
  version=$(printf '%s\n' "$version" | head -n 1)

  cd "$start" 2>/dev/null || cd "$HOME" || cd /
  case ":$PATH:" in
    *":$target_dir:"*) on_path=yes ;;
    *) on_path=no ;;
  esac
  # Until setup adds the folder to PATH, a shell finds the new binary only by its full path.
  run_as=adlc-next
  if [ $on_path = no ]; then run_as=$target; fi
  # Doctor fails when PATH finds no adlc-next. A release installed into a new folder is not on PATH yet, so doctor
  # gets the folder first on PATH, and the setup offer below adds it to the shell startup file.
  if [ -z "$ref" ] && [ $on_path = no ]; then
    PATH="$target_dir:$PATH" "$target" doctor </dev/null >"$work/doctor.log" 2>&1
  else
    "$target" doctor </dev/null >"$work/doctor.log" 2>&1
  fi
  doctor=$?
  cat "$work/doctor.log"

  say "installed $version"
  say "binary: $target"
  if [ $on_path = no ]; then
    say "path: $target_dir is not on PATH. When $target setup connects a harness, it adds the folder to your shell startup file. Else add this line to it: export PATH=\"$target_dir:\$PATH\""
  fi
  if [ -n "$found" ] && [ "$found" != "$target" ]; then
    say "warning: $found comes first on PATH, so a shell runs that one. Remove it, or put $target_dir before it on PATH."
  fi

  if [ "$doctor" -ne 0 ]; then
    say "doctor failed with exit code $doctor: $(tail -n 1 "$work/doctor.log")"
    say "next: fix what the doctor line says, then run $run_as doctor again."
    exit 8
  fi
  if [ "$(tail -n 1 "$work/doctor.log")" = OK ]; then
    say "doctor OK"
  else
    say "doctor: some checks are not OK yet. Fix each doctor line above that says missing, then run $run_as doctor again."
  fi
  if nothing_set_up "$work/doctor.log"; then
    offer_setup
  else
    report_restart "$work/doctor.log"
  fi
  exit 0
}

# Keep this call the last line: a download that stops before it runs nothing.
main "$@"
