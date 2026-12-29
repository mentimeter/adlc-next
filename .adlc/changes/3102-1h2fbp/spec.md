# Fold run data files in the pull request diff

## Intent

In a run's pull request, run data fills most of Files changed and hides the real change. Mark the run record and the ticket as generated in this repository, so GitHub folds them and reviewers see the change first. See [issue #3102](https://github.com/mentimeter/adlc-next/issues/3102).

## Done when

1. In this repository, Git reports `run-record.json` and `ticket.json` in any run folder as generated, and `spec.md` as not generated. GitHub reads the same mark, so it folds the first two files in Files changed and keeps the spec open.
2. When a run starts from a commit that holds the new marks, ADLC marks only those two run files as generated. A change to run data and to a source file raises the same signals as it does without the marks. (added by the planning agent)
3. The existing signal tests pass with no change.

## Behavior choices

- `spec.md` stays unmarked, because people read it in the pull request.
- Files in a nested folder of a run folder stay unmarked. The mark matches only files directly in a run folder.
- The signal rules stay as they are. They skip run data before they read the generated mark.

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
- No product code change. [`mark_generated`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc-signals/src/diff.rs#L320-L332) will set `generated` on these paths in a run whose base holds the marks. The rules ignore it for run data:
  - [`ignored`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc-signals/src/rules.rs#L82-L107) treats both names under `.adlc/changes/<run>/` as run data.
  - [`generated_exempt`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc-signals/src/rules.rs#L1420-L1427) already leaves run data out, and [`diff_rules`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc-signals/src/rules.rs#L1501-L1523), `wide` and `removal` skip run data before they read the mark.
  - Check 2 and Check 3.
- [`crates/adlc-signals/tests/it/git_diff.rs`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc-signals/tests/it/git_diff.rs#L1907-L1990): add one test, `repository_attributes_fold_two_run_files`, next to `generated_marks_come_from_the_base_only`. Check 2.
- Review packet: [`between_impl`](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/crates/adlc-review/src/packet.rs#L1388-L1418) stubs generated paths. Ticket and spec reach the reviewer as run documents, read apart from the diff. No check: the contract already states this rule, see [Generated files](https://github.com/mentimeter/adlc-next/blob/f79c0025fcefdc26d589f1fca63081ece36b80bb/docs/contract.md?plain=1#L2680-L2692).

### Implementation choices

- `*` in the attribute pattern matches one path segment, so only files directly in a run folder fold.
- The new test copies this repository's own `.gitattributes`, read at run time from `CARGO_MANIFEST_DIR` joined with `../../.gitattributes`, into a scratch repository's base commit. So the test follows the real file, not a copy of its lines.
- It is the one new integration test of this change. No vector row fits: vectors feed a built diff with fixed `generated` flags, while this behavior needs Git to read the real attribute file.

### Test plan

- Test: `crates/adlc-signals/tests/it/git_diff.rs`, new test `repository_attributes_fold_two_run_files`. Use the file's `repo`, `commit`, `oid` and `git` helpers.
  - Base commit: this repository's `.gitattributes`, `src/lib.rs`, and `ticket.json`, `run-record.json`, `spec.md` and `output/spec.md` under `.adlc/changes/run-1/`.
  - Change every file except the attribute file, then read the diff with `read_diff` against the base.
  - After `mark_generated`, the generated paths are exactly `.adlc/changes/run-1/run-record.json` and `.adlc/changes/run-1/ticket.json`.
  - `diff_rules(&diff, &RepoRules::default()).raised` equals the result for the same diff with every `generated` flag set to false.
- Unchanged: the signal rules skip run data before the generated mark, so these tests cover the retained behavior.
  - `crates/adlc-signals/src/config_only_tests.rs`
  - `crates/adlc-signals/tests/it/review.rs`
  - `crates/adlc-signals/tests/it/safety.rs`
  - `crates/adlc-next/tests/signals/signals.rs`
  - `crates/adlc-next/tests/review/review.rs`
- Unchanged: the test builds its own repository and attribute file, so this repository's marks do not reach it.
  - `crates/adlc-review/tests/it/provenance.rs`
- Unchanged: these tests call `read_diff` or `mark_generated` in scratch repositories with their own attribute files, and the plan changes neither function.
  - `crates/adlc-packs/tests/it/config_hooks.rs`
  - `crates/adlc-signals/tests/it/git_env.rs`
- Unchanged: `crates/adlc-signals/tests/it/git_diff.rs`: its existing tests, such as `generated_marks_come_from_the_base_only`, write their own attribute files and keep their expectations; the plan only adds a test.
- CI runs `cargo fmt`, `cargo clippy` and the affected tests.

### Checks

Check 1: `git check-attr linguist-generated .adlc/changes/run-1/run-record.json .adlc/changes/run-1/ticket.json .adlc/changes/run-1/spec.md`
Check 2: `cargo nextest run -p adlc-signals repository_attributes_fold_two_run_files`
Check 3: `cargo nextest run -p adlc-signals generated run_data`
