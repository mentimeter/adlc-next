#!/usr/bin/env bash
# A nextest setup script: test processes start the toolchain's own cargo and rustc, not the rustup proxy.
# nextest gives each test process the variables that this script writes to $NEXTEST_ENV.
# A fixture check runs cargo, and cargo runs rustc. Through the rustup proxy, each start parses the
# toolchain files again, which costs about 30 ms of CPU. The slow core tests start them hundreds of times.
# The toolchain is the same: cargo names in CARGO the cargo that runs nextest, and the proxy already
# gives each test process that toolchain in RUSTUP_TOOLCHAIN.
set -euo pipefail
: "${NEXTEST_ENV:?Run the tests with cargo nextest, which runs this script from .config/nextest.toml.}"
# nextest started without cargo: keep the PATH as it is.
cargo="${CARGO:-}"
[ -n "$cargo" ] || exit 0
bin="$(dirname "$cargo")"
# A cargo outside a toolchain folder: keep the PATH as it is.
[ -x "$bin/rustc" ] || exit 0
printf 'PATH=%s:%s\n' "$bin" "$PATH" >> "$NEXTEST_ENV"
