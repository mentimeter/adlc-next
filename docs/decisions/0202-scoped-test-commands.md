# Scoped test commands

Issue #202. The rules are in [contract §11.1](../contract.md#111-language-pack) and
[§12](../contract.md#12-settings-and-policy).

The whole test suite takes 300–473 seconds. One `done` has 540 seconds for its commands. Build must also run the
done-when checks; mutation needs a baseline and mutants. Keep those budgets and limits. Let a repository name a
smaller test command for changes wholly inside known paths.

`test.scopes` lists `{paths, command}` entries next to the full `test.command`. Select exactly one entry covering the
whole change, after dropping run data under the §5 exemption. Deleted and renamed-away paths count. No files, no
covering entry or several covering entries means the full command. Do not combine commands: that creates a new suite
with unclear coverage and runtime. Do not take the first match: reordering config must not silently choose coverage.
A changed `.adlc/config.json` always uses the full command, even when a scope's globs cover it.

Each step selects from the tree it checks. Nothing saves the choice in run state, following
[0059](0059-forged-run-state.md). The existing whole-config freeze protects the commands. Mutation selects from its
already-hashed snapshot, not another Git read before the baseline. Its cache key includes the selected command.

Test-first, build and static-checks statements name a selected scope in one `test-scope` evidence entry. It pins
scrubbed JSON with `command` and `paths`, rebuilt from verified frozen config and changed files. A notice names the
step and command.
Runs without scopes keep their existing statements. Done-when checks still run in full. Commands run without a shell.
Static-checks records the scope for its final checked tree, including a build rerun after the tree changes.

## Known limits

- Dependents' tests do not run in a scoped run. The Rust pack's static check
  `cargo clippy --offline --all-targets -- -D warnings` runs for the whole project and still catches compile breaks
  in dependents; CI runs the full suite.
- Overlapping entries that both cover the whole change fall back to the full command.
- A new test outside the entry during mutation falls back to the full command, with a new baseline and cache key.
- A falling-back change may not fit the budget. Split the change rather than raise the budget.

## Amended by #480

Review tests only the fix's diff before re-review, including changed tests and deleted paths but not run data under
`.adlc/changes/` (§5), as with single-scope selection. Run each covering scope command once in config order.
If any path is uncovered or `.adlc/config.json` changed, run the full `test.command` once instead. A changed frozen
config still refuses the check. A failure names the command and counts as a try without leaving the fixer.
A fix that reaches the rounds limit gets no quick rerun; if review later passes, the final full build covers it.
These quick checks are not statement evidence. `status` reports the latest choice from the run log.

After a code-changing fix passes review, reopen build with the full command, then rerun the scheduled static checks
and mutation. If the code changes again, review only that new diff before closing. The single-scope rule still
applies outside review reruns and the post-review full build.
