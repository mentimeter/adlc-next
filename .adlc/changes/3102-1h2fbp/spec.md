# Fold run data files in the pull request diff

## Intent

In a run's pull request, run data fills most of Files changed and hides the real change. Mark the run record and the ticket as generated in this repository, so GitHub folds them and reviewers see the change first. See [issue #3102](https://github.com/mentimeter/adlc-next/issues/3102).

## Done when

1. In this repository, Git reports `run-record.json` and `ticket.json` in any run folder as generated, and `spec.md` as not generated. GitHub reads the same mark, so it folds the first two files in Files changed and keeps the spec open.
2. A run whose base holds the new marks gets the same signals and the same level as before. The existing signal tests pass with no change.

## Behavior choices

- `spec.md` stays unmarked, because people read it in the pull request.
- No new test: the signal rules skip run data before they read the generated mark, so no rule result changes.

## Out of scope

- ADLC writes no attribute file in other repositories.
- Taking run data off the run branch. That is a separate change, issue #3103, and this one ships on its own.
- Other run data files, such as `questions.json`.
- A runnable check of GitHub's folding. Only a real pull request shows it; Check 1 shows Git's view of the same mark.
- A change to the review note for generated files. In this repository, a first-round review now shows a short note in place of the diffs of these two files. The reviewer still gets the whole ticket as a run document. The run record is written after review.

---

## Appendix

### Links

- `https://github.com/mentimeter/adlc-next/blob/main/.gitattributes`: read. It marks three OpenChamber bundles generated.
- `https://github.com/mentimeter/adlc-next/blob/main/crates/adlc-signals/src/diff.rs`: read. `mark_generated` reads the marks from the run base only.

### Changes

- [`.gitattributes`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/.gitattributes#L6-L10): add two lines under the OpenChamber block, with a short comment that says why `spec.md` stays open:

  ```
  .adlc/changes/*/run-record.json linguist-generated
  .adlc/changes/*/ticket.json linguist-generated
  ```

  Check 1.
- No code change. [`mark_generated`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc-signals/src/diff.rs#L320-L332) will set `generated` on these paths in a run whose base holds the marks. The rules ignore it for run data:
  - [`ignored`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc-signals/src/rules.rs#L82-L107) treats both names under `.adlc/changes/<run>/` as run data.
  - [`generated_exempt`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc-signals/src/rules.rs#L1420-L1427) already leaves run data out, and `diff_rules`, `wide` and `removal` skip run data before they read the mark.
  - Check 2.
- Review packet: [`between_impl`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc-review/src/packet.rs#L1388-L1418) stubs generated paths. Ticket and spec reach the reviewer as run documents, read apart from the diff. No check: the contract already states this rule, see [Generated files](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/docs/contract.md?plain=1#L2680-L2692).

### Implementation choices

- `*` in the attribute pattern matches one path segment, so only files directly in a run folder fold. Nested `output/` files keep their normal treatment.

### Test plan

- Unchanged: the signal rules skip run data before the generated mark, so the existing tests cover the retained behavior.
  - `crates/adlc-signals/tests/it/git_diff.rs`
  - `crates/adlc-signals/src/config_only_tests.rs`
  - `crates/adlc-signals/tests/it/review.rs`
  - `crates/adlc-signals/tests/it/safety.rs`
  - `crates/adlc-next/tests/signals/signals.rs`
  - `crates/adlc-next/tests/review/review.rs`
- Unchanged: the test builds its own repository and attribute file, so this repository's marks do not reach it.
  - `crates/adlc-review/tests/it/provenance.rs`
- CI runs `cargo fmt`, `cargo clippy` and the affected tests.

### Checks

Check 1: `git check-attr linguist-generated .adlc/changes/run-1/run-record.json .adlc/changes/run-1/ticket.json .adlc/changes/run-1/spec.md`
Check 2: `cargo nextest run -p adlc-signals generated run_data`
