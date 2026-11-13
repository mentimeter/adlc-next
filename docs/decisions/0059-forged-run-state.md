# Statement-backed frozen and built state

Issue #59. The rules are in [contract §11.1](../contract.md#111-language-pack) and
[§13](../contract.md#13-a-runs-state).

Run-directory JSON is writable by check commands. A matching replacement hash in `frozen.json` must not make a
rewritten test acceptable. A replacement `built.json` must not suppress the build checks for a new tree.

The core reads the validated local statement chain and passes the checked run start, last passing test-first subject
commit and build tree to [pack steps](../../crates/adlc-packs/src/steps.rs). It checks the saved base against
`state.json`'s signal baseline. Minimal runs refresh their checked diff without a plan;
the core supplies that tree until the closing minimal statement is recorded.
Build and static checks derive the frozen test paths from the run base to that subject commit, then compare the
cache hashes with the committed bytes, keeping clean statements' personal CRLF checkout exception. The base must
strictly precede test-first. An empty frozen test set refuses, as it does at the gate. They also keep
the existing whole-file and in-command cache checks.
Static checks rerun build checks unless HEAD has the recorded tree. The workflow still requires a clean commit.
The caches still record command snapshots; their contents cannot establish which tree passed build.

Mutation keeps its existing snapshot and in-command freeze checks. This change adds no Git reads before its baseline.
The gate already derives frozen tests from statement subjects and does not change.

The [forged-state scenarios](../../crates/adlc-packs/tests/forged_state.rs) pin rewritten hashes, dropped tests,
config added after test-first, forged bases, empty frozen test sets and forged build caches. The
[core wiring test](../../crates/adlc-core/src/build_steps.rs) pins the missing passing test-first statement refusal.
[Flag scenarios](../../crates/adlc-packs/tests/changes.rs) pin both index flags,
changed files that match the index and absent sparse entries. These use scratch repositories rather than JSONL
vectors because they need Git objects, index flags and mutable run state.

## Known limits

- `state.json` and `base` live in the same writable run folder. Check code can coordinate a forgery of all run files
  and the local statement ref. The local chain is unsigned, not authentication; only the gate decides.
  `unsigned_local_statement_ref_can_be_forged_too` pins the statement-ref trust limit.
- Without test-first, the config freeze still rests on run state alone. Pinned by
  `without_test_first_config_freeze_still_relies_on_run_state`.
- Code changed after build makes static checks rerun build checks on every call until a new build statement records
  that tree. Pinned by `forged_built_cache_cannot_skip_build_checks_and_rechecks_repeat`.

The ticket seal, filters and evidence keep their separate decisions. Other issue #59 items belong to #147.
