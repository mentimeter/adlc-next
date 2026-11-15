# Name the git upgrade required by the rebase check

## Intent

The rebase check uses `git patch-id --verbatim`, which needs git 2.39 or later.
Its current failure action asks the person to fetch objects. Name the required
upgrade instead so the person can fix an unsupported git installation.

## Done when

1. A failed `git patch-id --verbatim` still fails closed, but its error's next action tells the person to upgrade git to 2.39 or later, then retry verify, rather than fetch objects. A regression test under `crates/adlc-gate/tests` proves this behavior.
2. `crates/adlc-gate/README.md` documents that `git patch-id --verbatim` requires git 2.39 or later and tells the person to upgrade git to 2.39 or later, then retry verify when it fails.

## Out of scope

Other items of issue #103. Changes outside `crates/adlc-gate`, apart from the
required run planning files. Changes to rebase matching, certificate acceptance,
trusted git lookup, or the recovery actions for other git operations. No fallback
to a weaker patch-id mode and no new dependency.

## Behavior

Keep the existing verification flow. In the gate's git error handling, give a
failed `git patch-id --verbatim` an upgrade action instead of the generic fetch
action. Do not silently accept the change or skip the whitespace-exact check.

Use a deterministic integration regression test that exercises failure of
`git patch-id --verbatim` without requiring an old git installation. Assert that
verification fails and that the returned error's next action names upgrading git,
the minimum version 2.39, and retrying verify, not fetching objects. Keep test
fixtures synthetic and follow the existing integration-test patterns.

Document the requirement next to the README's rebase-check description. Use the
recovery sentence: "Upgrade git to 2.39 or later, then retry verify."

## Appendix

Check 1: `cargo test -p adlc-gate`

Check 2: `python3 -c 'from pathlib import Path; text = " ".join(Path("crates/adlc-gate/README.md").read_text().lower().split()); assert "git patch-id --verbatim" in text; assert "upgrade git to 2.39 or later, then retry verify" in text'`

Also run `cargo fmt --check` and `cargo clippy -p adlc-gate -- -D warnings`.
