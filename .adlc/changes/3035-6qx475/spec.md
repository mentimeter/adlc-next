# Base policy sets what a pull request must prove

## Intent

The base branch config and the organisation policy decide what a pull request must prove. The signed run record can meet a requirement, but it can never remove one. Today a fork can leave out a record, or add one, and skip CI tests or mutant testing. See [issue 3035](https://github.com/mentimeter/adlc-next/issues/3035).

## Done when

1. The base config leaves broad tests to CI, and the signed record has no broad-tests entry. Then the merge check in enforce mode fails when the CI checks did not pass on the signed commit. A base that runs broad tests locally still adds no CI requirement.
2. In enforce mode, a "mutant testing was off" record fails when the base config or the organisation policy sets mutant testing on. It still passes when both leave it off.
3. A run whose base config sets mutant testing off still passes the merge check end to end with its "off" record.
4. Each new case is a row in an existing test table, not a new test function.
5. The pull request lists the audit: each place where the signed record decides whether a check runs, and what changed.
6. The contract text matches the test table rows.

## Behavior choices

- The messages for a missing, pending or failed CI check stay as they are today.
- The organisation policy wins over the base config when it locks the mutant testing setting. With neither set, mutant testing is off.
- Tests that changed after the first test run stay information only in the merge check comment.
- Contract text states once that base policy creates every requirement.

## Out of scope

- Changes to how a run picks its mutant testing setting at start. A personal or one-run "off" still works locally.
- Large cases that the audit finds. Each gets a follow-up issue.

## Changed tests

- `crates/adlc-gate/tests/it/gate.rs`: the row "no evidence keeps today's result" of the broad tests table now expects a finding.
- `crates/adlc-gate/tests/it/gate.rs`: new rows in the not-run table for a base or organisation policy that sets mutant testing on.

---

## Appendix

### Links

- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc-gate/src/broad_tests.rs#L57-L64`: read at the run base; the early return when the certificate has no `broad-tests` entry.
- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc-gate/src/checks.rs#L1803-L1829`: read at the run base; the `mutation-off` loop checks signature, actor and shape only.
- `https://github.com/mentimeter/adlc-next/blob/main/docs/contract.md`: read at the run base; §6 "Mutation: off" and §10 "Mutation off" and "Broad tests in CI at the gate".
- `https://github.com/mentimeter/adlc-next/issues/3035`: read from the run's issue file.

### Changes

- [`crates/adlc-gate/src/broad_tests.rs`](https://github.com/mentimeter/adlc-next/blob/90ea684b36264ad143a9b92246ad217869f1aac7/crates/adlc-gate/src/broad_tests.rs#L35-L92): `check` reads `base_checks` first. When the base returns `Ok(None)`, a certificate without `broad-tests` adds nothing, as today; with the entry it keeps the "runs them locally" finding. When the base names CI checks, the CI checks run whether or not the entry exists. The entry, when present, is still validated with `evidence`. The doc comment changes to match. Check 1.
- [`crates/adlc-gate/src/checks.rs`](https://github.com/mentimeter/adlc-next/blob/90ea684b36264ad143a9b92246ad217869f1aac7/crates/adlc-gate/src/checks.rs#L1798-L1830): `mutation_off_valid` also needs the base policy mode to be off. A new helper resolves it from the trusted base: the organisation policy `lock["mutation.mode"]`, then `mutation.mode` of `.adlc/config.json` through `adlc_packs::config::mutation_mode`, then `off`. When the mode is `on`, the finding names the source and the fix, for example: `The mutation-off evidence says mutation testing was off, but the trusted base <config|policy> sets mutation.mode to "on"; run mutation in a new run, or set mutation.mode to "off" on the base branch.` Check 2.
- [`crates/adlc-gate/src/checks.rs`](https://github.com/mentimeter/adlc-next/blob/90ea684b36264ad143a9b92246ad217869f1aac7/crates/adlc-gate/src/checks.rs#L4179-L4196): `mutation_off` stays the shape check; the policy check sits beside it so both callers of `mutation_off_valid` (the required-step match and the gate comment) see the same result. Check 2.
- [`crates/adlc-gate/src/policy.rs`](https://github.com/mentimeter/adlc-next/blob/90ea684b36264ad143a9b92246ad217869f1aac7/crates/adlc-gate/src/policy.rs#L186-L265): the policy load already reads the organisation policy file that the base names; it exposes the locked `mutation.mode`, or the helper reads it the same way. Check 2.
- [`crates/adlc-gate/src/checks.rs`](https://github.com/mentimeter/adlc-next/blob/90ea684b36264ad143a9b92246ad217869f1aac7/crates/adlc-gate/src/checks.rs#L4542-L4600): `preserved_required_ci` checks the same base CI checks. The two routes must not report one missing check twice. Check 1.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/90ea684b36264ad143a9b92246ad217869f1aac7/docs/contract.md?plain=1#L28884-L28916): "Broad tests in CI at the gate" drops "A certificate without the entry keeps the gate result unchanged" and says the base decides. "Mutation off" at [L28623-L28627](https://github.com/mentimeter/adlc-next/blob/90ea684b36264ad143a9b92246ad217869f1aac7/docs/contract.md?plain=1#L28623-L28627) and §6 at [L8011-L8013](https://github.com/mentimeter/adlc-next/blob/90ea684b36264ad143a9b92246ad217869f1aac7/docs/contract.md?plain=1#L8011-L8013) add the base policy condition. §10 at [L27706](https://github.com/mentimeter/adlc-next/blob/90ea684b36264ad143a9b92246ad217869f1aac7/docs/contract.md?plain=1#L27706-L27706) states the rule once. No check: docs.
- Audit: the builder lists each place in `crates/adlc-gate/src` that reads a certificate's evidence, signals or caveats to decide whether a check runs, for the pull request body. Small cases get a fix and a table row here. No check: pull request text.

### Implementation choices

- Eval chains keep their own `eval` source rule; the gate refuses eval evidence as a person's certificate already.
- An invalid base `mutation.mode` or policy lock is a finding that names the base file, not a pass.

### Test plan

- Test: `crates/adlc-gate/tests/it/gate.rs`, `broad_tests_in_ci_need_each_base_ci_check_to_pass_on_the_certified_commit`:
  - "no evidence keeps today's result" becomes a row that expects the "did not run" finding;
  - new rows: no evidence with both checks passed passes; no evidence with one failed check fails;
  - "no evidence on a local base" stays a pass.
- Test: `crates/adlc-gate/tests/it/gate.rs`, `not_run_step_without_a_waiver_fails_enforce_and_warns`:
  - new `off:` rows: base config `mutation.mode` `on` fails; organisation policy lock `on` over a base `off` fails; organisation lock `off` over a base `on` passes;
  - "off: personal" and "off: repository" stay passes with no base mode.
- Test: `crates/adlc-next/tests/passes_gate/run_passes_gate.rs`, `mutation_off_records_not_run_evidence_that_passes_verify` still passes; its base config sets `mutation.mode` to `off`.
- Unchanged: rows of `crates/adlc-gate/src/preserved_behaviour_tests.rs` keep a base without `mutation.mode`, so `off` resolves from the default.
  - `crates/adlc-gate/src/preserved_behaviour_tests.rs`
- Unchanged: these tests do not reach the gate with a changed rule, or have no mutation-off record:
  - `crates/adlc-gate/tests/it/duplicate_keys.rs`
  - `crates/adlc-gate/tests/it/gate_practices.rs`
  - `crates/adlc-next/tests/build/mutation_step.rs`
  - `crates/adlc-next/tests/cli/repo_config.rs`
  - `crates/adlc-next/tests/cli/settings.rs`
- Unchanged: `crates/adlc-next/tests/passes_gate/run_passes_gate.rs`: `build_records_that_ci_runs_the_broad_tests` records `broad-tests` evidence, and `build_failure_surfaces_exact_base_ci_and_offers_fix_and_continue_through_safe_phases` does not run the gate on a certificate.
- CI runs `cargo clippy -- -D warnings` and `cargo fmt --check`.

### Checks

Check 1: `cargo nextest run -p adlc-gate broad_tests_in_ci_need_each_base_ci_check_to_pass_on_the_certified_commit`
Check 2: `cargo nextest run -p adlc-gate not_run_step_without_a_waiver_fails_enforce_and_warns`
Check 3: `cargo nextest run -p adlc-next mutation_off_records_not_run_evidence_that_passes_verify`
Check 4: pull-request: the diff adds no `#[test]` function; the new cases are rows in the two tables of `crates/adlc-gate/tests/it/gate.rs`.
Check 5: pull-request: the body lists each place in `crates/adlc-gate/src` where certificate evidence, signals or caveats decide whether a check runs, with the change or the reason to keep it.
Check 6: pull-request: the `docs/contract.md` sections "Broad tests in CI at the gate" and "Mutation off" describe the same cases as the table rows of Check 1 and Check 2.
