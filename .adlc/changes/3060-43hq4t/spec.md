# Report run records from a newer adlc-next instead of rejecting them

## Intent

An older `adlc-next verify` rejects run records that a newer adlc-next wrote, with a plain failure. People cannot tell that only the merge check is out of date. The check should name the newer writer and the fix, and never count such a record as checked. See [issue #3060](https://github.com/mentimeter/adlc-next/issues/3060).

## Done when

1. A run record with a field, step or result that the check does not know, from a newer adlc-next version, gets the outcome `newer-writer`. The same record from the same or an older version fails as today.
2. The result follows `gate.newerWriter`. With `warn`, the default, it passes with a warning, never a plain pass. With `fail`, it fails where the repository enforces the check. Both name the writer version, the check version and the fix.
3. A `newer-writer` record never counts as checked: its step reads "Not checked" in the status comment, never passed.
4. The signature and the exact-byte link of a `newer-writer` record to the record before it still run on its raw bytes. A bad signature or a broken link fails as today.
5. A `gate.newerWriter` value other than `warn` or `fail`, in the repository settings or the policy lock, stops the check with a message that names the fix.

## Behavior choices

- Default to warn: an enforced repository passes with a warning until it sets `fail`.
- With `fail`, a repository that only reports keeps reporting, as today.
- The organisation policy lock wins over the repository setting.
- Version number only: a higher version number is "newer". A build of a later commit with the same version number fails as today.
- Unknown data means fields, steps and results. The check ignores evidence names that it does not know, as today.

## Out of scope

- An older check does not learn to read new data.
- A setting that treats builds of `main` as official: leave it out of this change. A later issue can add it.
- The merge check workflow of this repository keeps its setup.
- Each case is a vector or table row, and the docs and verify template are updated: this is how the work is done. No check tests it, and the appendix covers it.
- Proof of the writer version: it is what the writer claims. With the default `warn`, anyone who can sign a run record can pass with a warning by claiming a newer version. A repository that needs more sets `fail`.

## Changed tests

- `conformance/vectors/evidence/statements.jsonl`: new vector lines for a newer writer and for the same unknown data from the same or an older version.
- `crates/adlc-evidence/tests/it/chain.rs`: a new table test for the signature and link checks of a newer-writer record.
- `crates/adlc-gate/tests/it/newer_writer.rs`: a new module with two table tests for the setting and for the "Not checked" row.
- `crates/adlc-gate/tests/it/main.rs`: registers the new module.
- `crates/adlc-gate/tests/it/gate.rs`: the producer policy table gains invalid `gate.newerWriter` rows.

---

## Appendix

### Links

- `https://github.com/mentimeter/adlc-next/blob/main/docs/getting-started.md`: read, through the copy at the run base. It says how to bump `ADLC_NEXT_VERSION`; it gains the newer-writer note.
- `https://github.com/mentimeter/adlc-next/blob/main/CONTRIBUTING.md`: read, through the copy at the run base. "Readers ship before writers" already exists at line 49.
- [`crates/adlc-evidence/src/chain.rs`](https://github.com/mentimeter/adlc-next/blob/be22080f4c8edc2ad80cb76d9cf6baffac7a3887/crates/adlc-evidence/src/chain.rs#L324-L421): `check_statements` rejects unknown fields as `not-canonical` and unknown results as `bad-result`. Changes.
- [`crates/adlc-evidence/src/chain.rs`](https://github.com/mentimeter/adlc-next/blob/be22080f4c8edc2ad80cb76d9cf6baffac7a3887/crates/adlc-evidence/src/chain.rs#L302-L322): `check_entries` runs `sign::verify` after the shape check. Changes.
- [`crates/adlc-evidence/src/statement.rs`](https://github.com/mentimeter/adlc-next/blob/be22080f4c8edc2ad80cb76d9cf6baffac7a3887/crates/adlc-evidence/src/statement.rs#L39-L95): strict `Statement`, `StepResult` and `Tool`. Unchanged.
- [`crates/adlc-gate/src/checks.rs`](https://github.com/mentimeter/adlc-next/blob/be22080f4c8edc2ad80cb76d9cf6baffac7a3887/crates/adlc-gate/src/checks.rs#L986-L1008): decode error "Invalid statement" and "Unknown statement step". Changes.
- [`crates/adlc-gate/src/lib.rs`](https://github.com/mentimeter/adlc-next/blob/be22080f4c8edc2ad80cb76d9cf6baffac7a3887/crates/adlc-gate/src/lib.rs#L179-L215): `check_chain`, `checks::check` and the producer check. Changes.
- [`crates/adlc-gate/src/lib.rs`](https://github.com/mentimeter/adlc-next/blob/be22080f4c8edc2ad80cb76d9cf6baffac7a3887/crates/adlc-gate/src/lib.rs#L241-L298): verdict from findings, violations and mode. Changes.
- [`crates/adlc-gate/src/report.rs`](https://github.com/mentimeter/adlc-next/blob/be22080f4c8edc2ad80cb76d9cf6baffac7a3887/crates/adlc-gate/src/report.rs#L95-L101): `Warn` exits 0, so it passes a required check. Unchanged.
- [`crates/adlc-gate/src/policy.rs`](https://github.com/mentimeter/adlc-next/blob/be22080f4c8edc2ad80cb76d9cf6baffac7a3887/crates/adlc-gate/src/policy.rs#L37-L68): `BasePolicy`. Changes.
- [`crates/adlc-gate/src/policy.rs`](https://github.com/mentimeter/adlc-next/blob/be22080f4c8edc2ad80cb76d9cf6baffac7a3887/crates/adlc-gate/src/policy.rs#L259-L390): base, policy and lock reading of gate keys. Changes.
- [`crates/adlc-gate/src/producer.rs`](https://github.com/mentimeter/adlc-next/blob/be22080f4c8edc2ad80cb76d9cf6baffac7a3887/crates/adlc-gate/src/producer.rs#L49-L108): `parse_version` and `compare_versions`. Changes: moves to adlc-evidence.
- [`crates/adlc-gate/src/matrix.rs`](https://github.com/mentimeter/adlc-next/blob/be22080f4c8edc2ad80cb76d9cf6baffac7a3887/crates/adlc-gate/src/matrix.rs#L12-L40): `Mark` and `Row`. Changes.
- [`crates/adlc-schema/src/lib.rs`](https://github.com/mentimeter/adlc-next/blob/be22080f4c8edc2ad80cb76d9cf6baffac7a3887/crates/adlc-schema/src/lib.rs#L4860-L4885): allowed `expect` values of the statement vectors. Changes.
- [`crates/adlc/src/conformance.rs`](https://github.com/mentimeter/adlc-next/blob/be22080f4c8edc2ad80cb76d9cf6baffac7a3887/crates/adlc/src/conformance.rs#L124-L150): the binary runs the same vectors. Unchanged.
- [`crates/adlc/src/dashboard/repo_settings.rs`](https://github.com/mentimeter/adlc-next/blob/be22080f4c8edc2ad80cb76d9cf6baffac7a3887/crates/adlc/src/dashboard/repo_settings.rs#L382-L389): known gate settings. Changes.
- [`crates/adlc/src/verify-ci-workflow.yml`](https://github.com/mentimeter/adlc-next/blob/be22080f4c8edc2ad80cb76d9cf6baffac7a3887/crates/adlc/src/verify-ci-workflow.yml#L1-L30): template header. Changes.
- [`crates/adlc-gate/tests/it/gate.rs`](https://github.com/mentimeter/adlc-next/blob/be22080f4c8edc2ad80cb76d9cf6baffac7a3887/crates/adlc-gate/tests/it/gate.rs#L1121-L1450): `producer_disclosure_warns_or_fails_from_base_policy`. Changes.
- [`crates/adlc-gate/tests/it/gate.rs`](https://github.com/mentimeter/adlc-next/blob/be22080f4c8edc2ad80cb76d9cf6baffac7a3887/crates/adlc-gate/tests/it/gate.rs#L3563-L3585): the newer approval schema message, a wording model. Unchanged.
- [`crates/adlc-gate/tests/it/main.rs`](https://github.com/mentimeter/adlc-next/blob/be22080f4c8edc2ad80cb76d9cf6baffac7a3887/crates/adlc-gate/tests/it/main.rs#L8-L20): test modules. Changes.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/be22080f4c8edc2ad80cb76d9cf6baffac7a3887/docs/contract.md?plain=1#L27928-L27951): producer disclosure and tool versions. Changes.
- [`docs/configuration.md`](https://github.com/mentimeter/adlc-next/blob/be22080f4c8edc2ad80cb76d9cf6baffac7a3887/docs/configuration.md?plain=1#L619-L620): gate setting rows. Changes.
- [`docs/getting-started.md`](https://github.com/mentimeter/adlc-next/blob/be22080f4c8edc2ad80cb76d9cf6baffac7a3887/docs/getting-started.md?plain=1#L427-L429): updating the pinned release. Changes.
- [`CONTRIBUTING.md`](https://github.com/mentimeter/adlc-next/blob/be22080f4c8edc2ad80cb76d9cf6baffac7a3887/CONTRIBUTING.md?plain=1#L49-L49): readers before writers. Changes.

### Changes

- `crates/adlc-evidence/src/release.rs`: gains the semantic version compare from `producer.rs`, so the chain check and the gate share it. Check 1.
- `crates/adlc-evidence/src/chain.rs`: `check_statements` reads `predicate.step`, `predicate.result` and `predicate.tool.version` from the JSON value. When strict decode, re-encoding or the result check fails, and the version parses and is newer than `CARGO_PKG_VERSION`, the statement is `newer-writer`. Type, ticket, subject and the `previous` SHA-256 link still run on the raw bytes. The chain continues; any other error wins; at the end it returns `newer-writer: Statement N: ...`. `check_entries` still runs `sign::verify` for each commit before it returns that error. Check 1, Check 4.
- `crates/adlc-gate/src/checks.rs`: an unknown step from a newer version is `newer-writer` too; same or older keeps "Unknown statement step". Check 2.
- `crates/adlc-gate/src/policy.rs`: `BasePolicy::newer_writer` (`Warn` or `Fail`, default `Warn`) from the base config, the policy and `lock["gate.newerWriter"]`; an invalid value refuses. Check 2, Check 5.
- `crates/adlc-gate/src/lib.rs`: on `newer-writer`, skips the run checks. `Fail` adds one finding; `Warn` adds a warning and sets `Verdict::Warn`. The line names writer version, gate version and the fix: update the gate pin, or publish a release that reads the data. Check 2.
- `crates/adlc-gate/src/matrix.rs`: one row per `newer-writer` step with detail "Not checked", `Mark::Fail` under `fail` and `Mark::Caveat` under `warn`; never `Mark::Pass`. Check 3.
- `crates/adlc-gate/src/producer.rs`: uses the shared compare. Check 5.
- `crates/adlc-schema/src/lib.rs`: allows `newer-writer` as an `expect` value. Check 1.
- `crates/adlc/src/dashboard/repo_settings.rs`: lists `gate.newerWriter` with `warn` and `fail`. No check: settings label only.
- `crates/adlc/src/verify-ci-workflow.yml`, `docs/getting-started.md`, `docs/configuration.md`, `docs/contract.md`, `CONTRIBUTING.md`: state the outcome, the setting and how to bump `ADLC_NEXT_VERSION`. No check: docs.

### Implementation choices

- Vectors use a version such as `999.0.0` for the newer writer and `0` for the older one.
- Names from the statement go through `report::name` after scrubbing, as in producer disclosure.

### Test plan

- Test: `conformance/vectors/evidence/statements.jsonl` gains `newer-writer` lines for an unknown predicate field, an unknown `tool` field and an unknown result; the same data with version `0` expects `not-canonical` or `bad-result`; a newer writer with a broken `previous` expects `broken-chain`.
- Test: `crates/adlc-gate/tests/it/newer_writer.rs` holds `newer_writer_follows_the_setting_contract`, rows over unset (reads as `warn`), `warn`, `fail`, a policy lock and enforce or warn mode, newer or same version, and an unknown step; and `newer_writer_is_never_certified_contract`, rows for the "Not checked" row under `warn` and `fail`. One module with two table tests; they write raw statement bytes, which the fixture's struct closure cannot.
- Test: `crates/adlc-evidence/tests/it/chain.rs` gains `newer_writer_keeps_signature_and_link_checks`, rows for a good signature, a changed byte after signing and a broken `previous` on a newer-writer statement.
- Test: `crates/adlc-gate/tests/it/gate.rs` producer table gains invalid base and lock rows.
- Unchanged: `crates/adlc-next/tests/cli/cli.rs`: the binary runs the new vectors with no code change.
- Unchanged: they check valid statements and errors whose outcome stays, with version `0`:
  - `crates/adlc-evidence/tests/it/eval.rs`
  - `crates/adlc-evidence/tests/it/waiver.rs`
- Unchanged: they call `BasePolicy::read`, which gains a field that they do not read:
  - `crates/adlc-gate/tests/it/duplicate_keys.rs`
  - `crates/adlc-gate/tests/it/gate_practices.rs`
  - `crates/adlc-next/tests/cli/repo_config.rs`
- Unchanged: `crates/adlc/src/dashboard/tests.rs`: it looks up other settings by key; a new key does not change them.
- Unchanged: `.github/scripts/workflow-security.test.ts`: it checks the template's install step, and only the header comment changes.
- Unchanged: they hold the words `release` or `statements` for other features:
  - `.github/scripts/release-gate.test.ts`
  - `apps/site/scripts/build.test.ts`
  - `crates/adlc-mutator/tests/it/main.rs`
  - `crates/adlc-next/tests/build/pull_request_step.rs`
- Unchanged: the gate tests in `crates/adlc-gate/tests/it/gate.rs` that use `check_chain`, `checks` or `StepResult` write only known data, so their outcomes stay.
- CI runs `cargo clippy -- -D warnings` and `cargo fmt --check`.

### Checks

Check 1: `cargo nextest run -p adlc-evidence vectors_match_check_statements`
Check 2: `cargo nextest run -p adlc-gate newer_writer_follows_the_setting_contract`
Check 3: `cargo nextest run -p adlc-gate newer_writer_is_never_certified_contract`
Check 4: `cargo nextest run -p adlc-evidence newer_writer_keeps_signature_and_link_checks`
Check 5: `cargo nextest run -p adlc-gate producer_disclosure_warns_or_fails_from_base_policy`
