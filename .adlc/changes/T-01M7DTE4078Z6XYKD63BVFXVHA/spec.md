# Tell the person to upgrade git when git patch-id --verbatim fails

## Intent

`git patch-id --verbatim` needs git 2.39 or later. On older git the gate's rebase check fails closed, which is right,
but its next action tells the person to check the clone and fetch the required objects. Fetching does not help. The
error must name the real fix: upgrade git to 2.39 or later, then retry verify. This is the "Old git" item of issue #103
only.

## Done when

1. When `git patch-id --verbatim` fails during verify, the gate refuses with a next action that tells the person to upgrade git to 2.39 or later, then retry verify, and does not tell them to fetch objects.
2. `crates/adlc-gate/README.md` says that the rebase check needs git 2.39 or later for `git patch-id --verbatim`, and that on older git the person should upgrade git to 2.39 or later, then retry verify.
3. All other gate tests still pass, and the next actions for other failed git operations are unchanged.
4. The change touches only files inside `crates/adlc-gate`, apart from this run's plan files.

## Out of scope

- The other items of issue #103.
- Detecting the git version up front, or any fallback that computes the patch id another way.
- Changes to `adlc-evidence`, the contract, CI workflows or any crate other than `adlc-gate`.

## Behavior

- In [`crates/adlc-gate/src/git.rs`](../../../crates/adlc-gate/src/git.rs), `run` picks the next action from the git
  operation. A failed `patch-id` (as called by `verbatim_patch_id`) gets its own next action: "Upgrade git to 2.39 or
  later, then retry verify." The gate still fails closed.
- The regression test lives in a new integration test file, `crates/adlc-gate/tests/old_git.rs`, so it runs in its own
  process and its `PATH` change cannot affect other tests. It puts a synthetic `git` shim first on an absolute `PATH`
  outside any checkout. The shim forwards every call to the real git, except a call that contains both `patch-id` and
  `--verbatim`, which exits with an error as an old git would. The test builds a rebased chain in which the old subject
  still resolves, so the rebase check runs `git patch-id --verbatim`. It asserts that verify refuses, that the report
  text names upgrading git to 2.39 or later and retrying verify, and that it does not name fetching.
- The README sentence goes next to the existing paragraph on `git patch-id --verbatim` in the rebase rule.

## Appendix

Check 1: `cargo test -p adlc-gate --test old_git`
Check 2: `grep -q upgrade[[:space:]]git[[:space:]]to[[:space:]]2.39[[:space:]]or[[:space:]]later crates/adlc-gate/README.md`
Check 3: `cargo test -p adlc-gate`
Check 4: `git diff --exit-code f57e39d...HEAD -- . :!crates/adlc-gate :!.adlc/changes/T-01M7DTE4078Z6XYKD63BVFXVHA`

Test plan: the new test in `crates/adlc-gate/tests/old_git.rs` fails before the fix, because the next action names
fetching the required objects, and passes after it.
