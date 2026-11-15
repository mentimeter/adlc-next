# Name the git upgrade required by the rebase check

## Intent

The rebase check needs git 2.39 or later. When git is older, the check fails and tells the person to fetch objects,
which does not help. Tell them to upgrade git instead, so they can fix it.

## Done when

1. When the rebase check fails because git is too old, it still fails, and it tells the person to upgrade git to 2.39 or later, then retry verify.
2. The gate's README says the rebase check needs git 2.39 or later, and what to do when it fails.

## Behavior choices

- The recovery sentence is "Upgrade git to 2.39 or later, then retry verify."
- The check never falls back to a weaker comparison, and never skips the check.

## Out of scope

- The other items of issue #103.
- How the rebase check matches commits, and which certificates it accepts.
- Recovery advice for other git failures.

---

## Appendix

### Changes

- `crates/adlc-gate`: in the gate's git error handling, a failed `git patch-id --verbatim` gets an upgrade action
  instead of the generic fetch action. The verification flow stays the same.
- `crates/adlc-gate/README.md`: the requirement, next to the rebase-check description.

### Implementation choices

- No new dependency, and no change outside `crates/adlc-gate` apart from the run's plan files.

### Test plan

- A deterministic integration test under `crates/adlc-gate/tests` makes `git patch-id --verbatim` fail without an old
  git installation. It asserts that verification fails, and that the next action names upgrading git, 2.39 and
  retrying verify, not fetching objects. Synthetic fixtures, in the style of the existing integration tests.
- Also run `cargo fmt --check` and `cargo clippy -p adlc-gate -- -D warnings`.

### Checks

Check 1: `cargo test -p adlc-gate`
Check 2: `python3 crates/adlc-gate/check_readme.py`
