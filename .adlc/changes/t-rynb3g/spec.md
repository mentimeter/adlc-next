# Simplify the ADLC status comment wording

## Intent

The status comment that ADLC posts on a pull request uses long warnings for normal cases. The owner read it on pull request 3142 and asked for shorter text and calmer marks. Some items already work on main, because that comment came from an older published release. This change ships the rest and keeps tests for the items that already work.

## Done when

1. The comment heading reads `### 🧭 ADLC`.
2. When the pull request author approved the plan automatically, the plan approval row shows ☑️ and the text "Approved automatically".
3. When the express lane approved the plan, the row shows the same ☑️ and text, and a run with no other problem says "Passed", not "Passed with warnings".
4. A build off its release tag commit gets a shorter note. It reads: Producer disclosure: `build <version>` is not the commit of release tag `<tag>`; a local or fork build may have written the statement.
5. The mutation checks row that said "Off for this run; no mutant tested the tests" now says "Disabled".
6. The level bullet keeps four dots, such as `full ●●●○`, and the short commit in the "Valid on" row stays a link to the commit page. (added by the planning agent)
7. When a run leaves the broad tests to CI, the comment does not report a failed CI check on the commit. (added by the planning agent)

## Behavior choices

- The disclosure note leaves out the commit of the release tag. The plain-text report keeps it.
- Another caveat on the plan approval row, such as changed checks, still shows the warning mark.
- A root cause that names the plan approval step still turns its row to a warning or a failure.

## Out of scope

- The text of the plain-text report.
- The disclosure text when the repository requires an official build. That case fails the gate.
- The rule that installs the newest published release in the CI workflow. The fixes reach other pull requests after the next release.
- The test-first row text "Off for this run; the builder wrote the tests at build".

## Changed tests

- `crates/adlc-gate/src/matrix.rs`: the in-file unit tests pin the heading, the row texts and the marks.
- `crates/adlc-gate/tests/it/exempt_paths.rs`: it asserts the old heading.
- `crates/adlc-gate/tests/it/bot_accounts.rs`: it asserts the old heading.
- `crates/adlc-gate/tests/it/gate.rs`: one helper builds the old heading; the producer test says the comment holds no build commit; the express test gains comment asserts.

---

## Appendix

### Links

- `https://github.com/mentimeter/adlc-next/pull/3142`: read. The ADLC comment came from the published release `v0.1.0-alpha.7`, which [`.github/workflows/gate.yml`](https://github.com/mentimeter/adlc-next/blob/0be031cc36df0a901e8d1f4febcb81c80cf6fd91/.github/workflows/gate.yml#L28-L41) installs. Main already shows four dots, links the commit, and does not read CI results.

### Changes

- [`crates/adlc-gate/src/matrix.rs`](https://github.com/mentimeter/adlc-next/blob/0be031cc36df0a901e8d1f4febcb81c80cf6fd91/crates/adlc-gate/src/matrix.rs#L605-L616): the heading becomes `### 🧭 ADLC`. Check 1.
- [`Mark`](https://github.com/mentimeter/adlc-next/blob/0be031cc36df0a901e8d1f4febcb81c80cf6fd91/crates/adlc-gate/src/matrix.rs#L12-L33) and [`plan_approval`](https://github.com/mentimeter/adlc-next/blob/0be031cc36df0a901e8d1f4febcb81c80cf6fd91/crates/adlc-gate/src/matrix.rs#L265-L289): add a `Mark` variant for an automatic approval, with symbol ☑️. When `express_approved` or `github_approved` holds and no other caveat applies, the row is that mark with "Approved automatically". With another caveat the row stays ⚠️ and starts "Approved automatically, but". Check 2, Check 3.
- [Row marks in `comment`](https://github.com/mentimeter/adlc-next/blob/0be031cc36df0a901e8d1f4febcb81c80cf6fd91/crates/adlc-gate/src/matrix.rs#L660-L676): a cause that names the step treats the new mark like a pass. Check 2.
- [Verdict](https://github.com/mentimeter/adlc-next/blob/0be031cc36df0a901e8d1f4febcb81c80cf6fd91/crates/adlc-gate/src/lib.rs#L359-L375): no change; it reads findings, never marks, and an automatic approval adds no finding. Check 3.
- [`crates/adlc-gate/src/producer.rs`](https://github.com/mentimeter/adlc-next/blob/0be031cc36df0a901e8d1f4febcb81c80cf6fd91/crates/adlc-gate/src/producer.rs#L318-L330): the non-required `comment` text becomes `Producer disclosure: {name("build <build>")} is not the commit of release tag {tag}; a local or fork build may have written the statement.` Check 4.
- [`not_run`](https://github.com/mentimeter/adlc-next/blob/0be031cc36df0a901e8d1f4febcb81c80cf6fd91/crates/adlc-gate/src/matrix.rs#L170-L175): the `mutation_off` detail becomes "Disabled". Check 5.
- [Level dots](https://github.com/mentimeter/adlc-next/blob/0be031cc36df0a901e8d1f4febcb81c80cf6fd91/crates/adlc-gate/src/matrix.rs#L620-L633) and [`certificate`](https://github.com/mentimeter/adlc-next/blob/0be031cc36df0a901e8d1f4febcb81c80cf6fd91/crates/adlc-gate/src/matrix.rs#L580-L602): no change. Check 6.
- [`broad_tests::check`](https://github.com/mentimeter/adlc-next/blob/0be031cc36df0a901e8d1f4febcb81c80cf6fd91/crates/adlc-gate/src/broad_tests.rs#L48-L137): no change; it reads no CI results. Check 7.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/0be031cc36df0a901e8d1f4febcb81c80cf6fd91/docs/contract.md?plain=1#L28202-L28264): the disclosure example, the heading line, a ☑️ row in the result table, and the ⚠️ row no longer lists a plan that no person approved. No check: docs.

### Implementation choices

- A new `Mark` variant keeps the symbol in one place, next to the other marks.
- The comment finds its old copy by the marker line, never by the heading ([`comment.rs`](https://github.com/mentimeter/adlc-next/blob/0be031cc36df0a901e8d1f4febcb81c80cf6fd91/crates/adlc-gate/src/comment.rs#L81-L81)). So a new heading still edits the old comment in place.
- `report::name` wraps the whole `build <version>` text in one code span, as the owner's text shows.

### Test plan

- Test: `crates/adlc-gate/tests/it/exempt_paths.rs`: new heading text.
- Test: `crates/adlc-gate/tests/it/gate.rs`: `permitted_express_approval_is_certified_and_disclosed` asserts the ☑️ row and `✅ **Passed**` in the comment; `producer_disclosure_warns_or_fails_from_base_policy` asserts the new note and that the comment leaves out the release tag commit.
- The in-file unit tests in `crates/adlc-gate/src/matrix.rs` get table rows for the author approval, the express lane and the mutation text.
- Unchanged: `crates/adlc-gate/tests/it/main.rs`: it only lists the test modules.
- Unchanged: they read the mutation-off route, not the comment text.
  - `crates/adlc-next/tests/build/mutation_step.rs`
  - `crates/adlc-next/tests/passes_gate/run_passes_gate.rs`
- CI runs `cargo fmt` and `cargo clippy`.

### Checks

Check 1: `cargo nextest run -p adlc-gate exempt_paths`
Check 2: `cargo nextest run -p adlc-gate rows_summarise_each_step_once`
Check 3: `cargo nextest run -p adlc-gate permitted_express_approval_is_certified_and_disclosed`
Check 4: `cargo nextest run -p adlc-gate producer_disclosure_warns_or_fails_from_base_policy`
Check 5: `cargo nextest run -p adlc-gate matrix::tests`
Check 6: `cargo nextest run -p adlc-gate comment_layouts`
Check 7: `cargo nextest run -p adlc-gate broad_tests_in_ci_never_read_ci_results`
