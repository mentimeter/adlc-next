# Run the gate from a workflow the pull request cannot change, and attest releases

## Intent

A pull request must not change the check that judges it. Each release gets a signed record that it came from our
release workflow, and the check installs only such a release instead of compiling one. See
[issue 3034](https://github.com/mentimeter/adlc-next/issues/3034).

## Done when

1. A tagged release attests each archive and `SHA256SUMS` in a separate job that checks out no code, before the release goes public.
2. The install step of the consumer workflow fails on a changed archive and on an archive that another workflow attested. A release with no attestation passes with one line that says so.
3. A pull request that edits `.github/workflows/gate.yml` still runs the version from `main`, with one run per pull request.
4. No step of the check job checks out or runs a file from the pull request, and no step compiles `adlc-next`.
5. `CONTRIBUTING.md` states the rule: a release that reads a new field ships before any change writes it.
6. `actionlint` passes on the release workflow, the check workflow and the consumer template.

## Out of scope

- Making `adlc-gate` a required check and setting the base mode to enforce: the issue orders a separate commit. It comes after the new trigger is on `main` and one pull request has passed.
- What the check verifies: later phases change that.
- Signing the npm packages again: npm publishing already has its own provenance.
- Refusing a release with no attestation: the issue lets it pass with one line. Someone who replaces both release files and drops the attestation still passes, as today.
- An attested release for this repository's check: the newest release gets one at the next tag. Until then the check prints the one line.

## Changed tests

- `crates/adlc-next/tests/cli/init.rs`: the template test checks the new verify order; a table test runs the install step.
- `.github/scripts/workflow-security.test.ts`: the check workflow now runs from the base branch, so its exact network lines join the allow lists.
- `release/npm/test/workflow.test.mjs`: the job list, permissions and `needs` rules gain the signing job; one test for that job.
- `release/npm/test/archive-future.test.mjs`: the release job's `needs` list gains the signing job.

---

## Appendix

### Links

- `https://github.com/mentimeter/adlc-next/blob/main/.github/workflows/gate.yml`: read, at the run base. Runs on `pull_request`, builds with cargo, checks out the head.
- `https://github.com/mentimeter/adlc-next/blob/main/.github/workflows/gate.yml#L30`: read. The comment says the workflow file comes from the pull request.
- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc/src/verify-ci-workflow.yml`: read. Already has the trusted shape.
- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc/src/verify-ci-workflow.yml#L55-L70`: read. Checksum check only.
- `https://github.com/mentimeter/adlc-next/blob/main/.github/workflows/release.yml#L373`: read. `id-token: write` serves npm trusted publishing (`npm publish --provenance` in `release/npm/pack.mjs`).
- `https://github.com/mentimeter/adlc-next/blob/main/.github/workflows/release.yml`: read.
- `https://github.com/mentimeter/adlc-next/blob/main/docs/contract.md#the-learn-job-in-ci`: read. The learn `sign` job is the model.
- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc/src/learn/verify.rs`: read. `signature_check` gives the `gh attestation verify` flags.
- `https://github.com/mentimeter/adlc-next/blob/main/CONTRIBUTING.md`: read.
- `https://github.com/mentimeter/adlc-next/blob/main/.adlc/config.json`: read. The base already sets `gate.mode` to `warn`.
- `https://github.com/mentimeter/adlc-next/blob/main/docs/how-it-works.md#the-pull-request-gate`: read.

### Changes

- [`.github/workflows/release.yml`](https://github.com/mentimeter/adlc-next/blob/90ea684b36264ad143a9b92246ad217869f1aac7/.github/workflows/release.yml#L362-L374): add a `sign` job, modelled on the learn `sign` job in [`crates/adlc/src/learn/ci-workflow.yml`](https://github.com/mentimeter/adlc-next/blob/90ea684b36264ad143a9b92246ad217869f1aac7/crates/adlc/src/learn/ci-workflow.yml#L159-L180). It runs only on a tag push, downloads the `archives` artifact, and runs `actions/attest-build-provenance` (same pinned SHA) on the three archives and `SHA256SUMS`. It alone holds `attestations: write`; it holds `id-token: write` for the signature. The `release` job needs `sign`, so attestations exist before the draft goes public. The `release` job keeps `id-token: write` for npm trusted publishing (see D2). Check 1.
- [`crates/adlc/src/verify-ci-workflow.yml`](https://github.com/mentimeter/adlc-next/blob/90ea684b36264ad143a9b92246ad217869f1aac7/crates/adlc/src/verify-ci-workflow.yml#L49-L70): after the checksum check and before `tar`, look up attestations for the archive digest. With none, print one line that the release has no provenance and go on. Else run `gh attestation verify "$asset" --repo mentimeter/adlc-next --signer-workflow mentimeter/adlc-next/.github/workflows/release.yml --source-ref "refs/tags/v$ADLC_NEXT_VERSION" --deny-self-hosted-runners`; a failure fails the step. Update the header comment: what the attestation proves (built by our release workflow from that tag on a hosted runner) and what it does not (that the code is correct). Check 2, Check 6.
- [`.github/workflows/gate.yml`](https://github.com/mentimeter/adlc-next/blob/90ea684b36264ad143a9b92246ad217869f1aac7/.github/workflows/gate.yml#L1-L62): copy the template shape. `pull_request_target` on `main`; concurrency `gate-${{ github.event.pull_request.number }}`; keep the same-repository `if:`, job name `adlc-gate` and `--mode warn` fallback. Replace `rust-setup` and `cargo build` with the template install step, but pick the newest published release (drafts left out, prereleases kept) that has the Linux archive, through `gh api`. One checkout of the base SHA, then the template's head fetch as git objects; `verify` runs in the base checkout. Check 3, Check 4, Check 6.
- [`.github/scripts/workflow-security.test.ts`](https://github.com/mentimeter/adlc-next/blob/90ea684b36264ad143a9b92246ad217869f1aac7/.github/scripts/workflow-security.test.ts#L44-L75): per D1, add the exact install, attestation and head-fetch lines of `gate.yml` to the allow lists, each with a comment. Add two tests on `gate.yml`: `the gate runs from the base branch, one run per pull request` and `the gate installs a verified release and never builds or runs head code`. Check 3, Check 4.
- [`release/npm/test/workflow.test.mjs`](https://github.com/mentimeter/adlc-next/blob/90ea684b36264ad143a9b92246ad217869f1aac7/release/npm/test/workflow.test.mjs#L278-L330): add `sign` to the job list; its permissions are exactly `attestations: write` and `id-token: write`; it needs `codeql-alerts`, `plan` and `archives`; `release` needs `sign`. Add `the release attests each archive and SHA256SUMS in a sign job that runs no code`: no checkout, no `run:`, the four subjects, and only on a planned tag push. Check 1.
- [`release/npm/test/archive-future.test.mjs`](https://github.com/mentimeter/adlc-next/blob/90ea684b36264ad143a9b92246ad217869f1aac7/release/npm/test/archive-future.test.mjs#L148-L156): the `needs` line of the release job adds `sign`. Check 1.
- [`crates/adlc-next/tests/cli/init.rs`](https://github.com/mentimeter/adlc-next/blob/90ea684b36264ad143a9b92246ad217869f1aac7/crates/adlc-next/tests/cli/init.rs#L2549-L2664): extend `the_verify_workflow_is_pinned_and_trusts_only_the_base` with the order checksum, attestation, unpack, and the verify flags. Add `the_verify_install_step_refuses_a_changed_or_foreign_archive`: it runs the rendered install step under bash with a stub `gh` on `PATH`, as table rows: attested archive passes; changed archive fails; archive attested by another workflow fails; release with no attestation passes and prints the line. Check 2.
- [`CONTRIBUTING.md`](https://github.com/mentimeter/adlc-next/blob/90ea684b36264ad143a9b92246ad217869f1aac7/CONTRIBUTING.md?plain=1#L40-L56): add the readers-before-writers rule. Check 5.
- [`docs/how-it-works.md`](https://github.com/mentimeter/adlc-next/blob/90ea684b36264ad143a9b92246ad217869f1aac7/docs/how-it-works.md?plain=1#L352-L370): the gate runs a verified release from a workflow on the base branch; say what the attestation proves and what it does not. No check: docs.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/90ea684b36264ad143a9b92246ad217869f1aac7/docs/contract.md?plain=1#L10916-L10922): the template text adds the attestation check and its no-attestation line, and names the new conformance test. Check 2.

### Implementation choices

- No attestation means the attestations API lists none for the archive digest. Any attestation that exists must pass `gh attestation verify`, so a foreign one fails.
- Add `attestations: read` to a job only if `gh attestation verify` needs it; update the template permission test to match.
- The stub `gh` in the table test records its arguments, so a row also checks the verify flags. Build stub output at run time; commit no credential-shaped string.

### Test plan

- Test: `crates/adlc-next/tests/cli/init.rs`
- Test: `.github/scripts/workflow-security.test.ts`
- Test: `release/npm/test/workflow.test.mjs`
- Test: `release/npm/test/archive-future.test.mjs`
- CI tools: `actionlint`, run locally.
- Unchanged: they name a release or `SHA256SUMS` for other code that the plan does not change.
  - `.github/scripts/release-gate.test.ts`
  - `apps/site/scripts/build.test.ts`
  - `conformance/packs/rust/test-repo/tests/hollow.rs`
  - `crates/adlc-next/tests/build/pull_request_step.rs`
  - `.github/scripts/platforms-workflow.test.ts`

### Checks

Check 1: `node --test release/npm/test/workflow.test.mjs release/npm/test/archive-future.test.mjs`
Check 2: `cargo nextest run --offline -p adlc-next --test cli init::the_verify_`
Check 3: `node --test --test-name-pattern "the gate runs from the base branch" .github/scripts/workflow-security.test.ts`
Check 4: `node --test .github/scripts/workflow-security.test.ts`
Check 5: pull-request: CONTRIBUTING.md states that a release that reads a new field ships before any change writes it
Check 6: `actionlint .github/workflows/gate.yml .github/workflows/release.yml crates/adlc/src/verify-ci-workflow.yml`
